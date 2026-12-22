//! What the two compare dialogs share (#526 versions, #599 a turn): the
//! Side / Overlay / Source tabs, the two frames laid out at the Studio's
//! device width at one scale, their linked scrolling and slides, the
//! overlay (a split or an opacity) and the source's line diff.

use super::bridge;
use super::icons::{Glyph, icon};
use super::studio::{DESKTOP_WIDTH, StudioCtx, observe_size};
use super::tasks::live;
use crate::i18n::{T, t, tf};
use crate::preview_bridge::{BridgeMsg, Slide};
use leptos::prelude::*;
use od_contracts::{DiffRow, DiffRowKind, TurnDiffResponse, VersionDiffResponse};

/// The changed slide after `at` (`forward`) or before it.
#[must_use]
pub fn next_change(changed: &[u32], at: u32, forward: bool) -> Option<u32> {
    if forward {
        changed.iter().copied().find(|&i| i > at)
    } else {
        changed.iter().rev().copied().find(|&i| i < at)
    }
}

/// Whether a frame's report of slide `active` says it is where the shared
/// slide `want` puts it (a frame with fewer slides stops at its last).
#[must_use]
pub fn in_step(active: u32, count: u32, want: u32) -> bool {
    active == want.min(count.saturating_sub(1))
}

/// Whether a frame's report is news of where it is: nothing asked of it is
/// still to be answered, or this is the answer to the last of it.
#[must_use]
pub fn settled(asked: Option<u32>, answers: Option<u32>) -> bool {
    asked.is_none() || asked == answers
}

/// The width a frame lays its page out at and the scale it is drawn at,
/// in a box `box_w` px wide: the device's width (Desktop: the box, at
/// least [`DESKTOP_WIDTH`], as the preview), scaled down to fit, never up.
/// Both frames of a dialog take the same box, so the same scale.
#[must_use]
pub fn fit(device: Option<u32>, box_w: f64) -> (f64, f64) {
    let width = device.map_or_else(|| box_w.max(f64::from(DESKTOP_WIDTH)), f64::from);
    if box_w < 1.0 || width < 1.0 {
        // Not measured yet (the dialog's first frame).
        return (width, 1.0);
    }
    (width, (box_w / width).min(1.0))
}

/// The CSS of a frame laid out at [`fit`] in a box `(w, h)`: centred when
/// narrower than the box, as tall as the box once scaled. Placed from the
/// left in a right-to-left page too (`right:auto`), as it scales from there.
#[must_use]
pub fn fit_style(device: Option<u32>, (box_w, box_h): (f64, f64)) -> String {
    let (width, scale) = fit(device, box_w);
    let left = ((box_w - width * scale) / 2.0).max(0.0);
    format!(
        "width:{width:.0}px;height:{:.2}px;left:{left:.2}px;right:auto;bottom:auto;transform:scale({scale:.4});transform-origin:0 0",
        box_h.max(1.0) / scale
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Side,
    Overlay,
    Source,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Over {
    Split,
    Fade,
}

/// The tab shown and the overlay's mode and amount.
#[derive(Debug, Clone, Copy)]
pub struct Modes {
    pub view: RwSignal<View>,
    pub over: RwSignal<Over>,
    pub amount: RwSignal<u32>,
}

impl Modes {
    #[must_use]
    pub fn new() -> Self {
        Self {
            view: RwSignal::new(View::Side),
            over: RwSignal::new(Over::Split),
            amount: RwSignal::new(50),
        }
    }

    /// The overlay's part of side `side`'s frame style (B over A).
    fn overlay(self, side: usize) -> String {
        match (side, self.view.get(), self.over.get()) {
            (1, View::Overlay, Over::Split) => {
                format!(";clip-path: inset(0 0 0 {}%)", self.amount.get())
            }
            (1, View::Overlay, Over::Fade) => {
                format!(";opacity: {}", f64::from(self.amount.get()) / 100.0)
            }
            _ => String::new(),
        }
    }

    /// Whether the Source tab is shown: the stage keeps its heads (Keep,
    /// Restore: focus may come back to them) and hides its frames
    /// (`.compare-stage.sourced`).
    #[must_use]
    pub fn sourced(self) -> bool {
        self.view.get() == View::Source
    }
}

impl Default for Modes {
    fn default() -> Self {
        Self::new()
    }
}

/// The size of the box the frames sit in, and the device they lay out at.
#[derive(Debug, Clone, Copy)]
pub struct Fit {
    /// Put on side A's `.compare-box`: B's is the same size (side by side
    /// or over it).
    pub node: NodeRef<leptos::html::Div>,
    size: RwSignal<(f64, f64)>,
    device: RwSignal<Option<u32>>,
}

impl Fit {
    #[must_use]
    pub fn new(ctx: StudioCtx) -> Self {
        let node = NodeRef::new();
        Self {
            node,
            size: observe_size(node),
            device: ctx.device_width,
        }
    }

    /// The node ref of side `side`'s box: A's is measured.
    #[must_use]
    pub fn node_for(self, side: usize) -> NodeRef<leptos::html::Div> {
        if side == 0 { self.node } else { NodeRef::new() }
    }

    fn style(self) -> String {
        fit_style(self.device.get(), self.size.get())
    }
}

fn frame_of(node: NodeRef<leptos::html::Iframe>) -> Option<web_sys::HtmlIFrameElement> {
    node.get_untracked().map(|f| {
        let el: &web_sys::HtmlIFrameElement = &f;
        el.clone()
    })
}

/// The two frames, linked: a scroll in one scrolls the other, a slide
/// moved in one moves the other, `[` and `]` step through the changed
/// slides, and Esc in a frame closes the dialog.
#[derive(Debug, Clone, Copy)]
pub struct Linked {
    pub frames: [NodeRef<leptos::html::Iframe>; 2],
    counts: [RwSignal<Option<u32>>; 2],
    pub slide: RwSignal<u32>,
    changed: Memo<Option<Vec<u32>>>,
    /// The last move each frame was asked for, until it answers.
    asked: [StoredValue<Option<u32>>; 2],
    /// The id of the last move asked of either frame.
    last_id: StoredValue<u32>,
}

impl Linked {
    /// Listens to both frames (and `[` `]` on the dialog) until the
    /// component that calls it goes.
    pub fn new(diff: RwSignal<Option<Result<LineDiff, String>>>, on_esc: Callback<()>) -> Self {
        let changed = Memo::new(move |_| {
            diff.with(|d| {
                d.as_ref()
                    .and_then(|d| d.as_ref().ok())
                    .and_then(|d| d.changed_slides.clone())
            })
        });
        let linked = Self {
            frames: [NodeRef::new(), NodeRef::new()],
            counts: [RwSignal::new(None), RwSignal::new(None)],
            slide: RwSignal::new(0),
            changed,
            asked: [StoredValue::new(None), StoredValue::new(None)],
            last_id: StoredValue::new(0),
        };
        let messages = window_event_listener(leptos::ev::message, move |ev| {
            let Some((side, msg)) = (0..2).find_map(|side| {
                let frame = frame_of(linked.frames[side])?;
                bridge::decode_from(&ev, &[frame]).map(|(_, msg)| (side, msg))
            }) else {
                return;
            };
            let other = 1 - side;
            match msg {
                BridgeMsg::Scroll { x, y } => {
                    linked.post(
                        other,
                        &serde_json::json!({ "type": "od:scroll-to", "x": x, "y": y }),
                    );
                }
                BridgeMsg::DeckReady { count } => {
                    linked.counts[side].set(Some(count));
                    linked.place(side);
                }
                BridgeMsg::SlideState {
                    active,
                    count,
                    request_id,
                } => {
                    linked.counts[side].set(Some(count));
                    // On its way to a slide asked for: what it says before
                    // it answers is from where it was, not the user's move.
                    let asked = linked.asked[side].get_value();
                    if !settled(asked, request_id) {
                        return;
                    }
                    linked.asked[side].set_value(None);
                    // The user moved this frame's deck itself: the other follows.
                    if !in_step(active, count, linked.slide.get_untracked()) {
                        linked.slide.set(active);
                        linked.place(other);
                    }
                }
                BridgeMsg::Esc => on_esc.run(()),
                BridgeMsg::CompareKey { key } => linked.jump(key == "]"),
                _ => {}
            }
        });
        // `[` and `]` from the dialog's own controls; a text field keeps them.
        let keys = window_event_listener(leptos::ev::keydown, move |ev| {
            let key = ev.key();
            if (key != "[" && key != "]")
                || ev.ctrl_key()
                || ev.meta_key()
                || ev.alt_key()
                || super::studio::is_editing(&ev)
            {
                return;
            }
            ev.prevent_default();
            linked.jump(key == "]");
        });
        on_cleanup(move || {
            messages.remove();
            keys.remove();
        });
        linked
    }

    /// Another page in the frames: no deck until it says so, on its first slide.
    pub fn reset(self) {
        self.counts[0].set(None);
        self.counts[1].set(None);
        self.slide.set(0);
    }

    /// Asks side `side`'s frame for the shared slide. Its answer shows the
    /// slide buttons too, so asked on every load: a lost `od:deck-ready`
    /// does not hide them (#654). A page that is no deck answers nothing.
    fn place(self, side: usize) {
        self.last_id.update_value(|id| *id = id.wrapping_add(1));
        let id = self.last_id.get_value();
        self.asked[side].set_value(Some(id));
        self.post(side, &Slide::Go(self.slide.get_untracked()).asked(id));
    }

    fn post(self, side: usize, msg: &serde_json::Value) {
        if let Some(f) = frame_of(self.frames[side]) {
            bridge::post(&f, msg);
        }
    }

    fn go(self, i: u32) {
        self.slide.set(i);
        for side in 0..2 {
            self.place(side);
        }
    }

    fn jump(self, forward: bool) {
        let to = self.changed.with_untracked(|c| {
            c.as_deref()
                .and_then(|c| next_change(c, self.slide.get_untracked(), forward))
        });
        if let Some(i) = to {
            self.go(i);
        }
    }

    fn deck(self) -> bool {
        self.counts[0].get().or(self.counts[1].get()).is_some()
    }

    fn total(self) -> u32 {
        self.counts[0]
            .get()
            .unwrap_or(0)
            .max(self.counts[1].get().unwrap_or(0))
    }

    fn can_jump(self, forward: bool) -> bool {
        self.changed.with(|c| {
            c.as_deref()
                .and_then(|c| next_change(c, self.slide.get(), forward))
                .is_some()
        })
    }
}

/// Side `side`'s frame: laid out at the device width ([`Fit`]), under the
/// overlay's split or opacity when it is B. A page from `src` (a turn's,
/// with its files beside it, #602) or `srcdoc` (a version's).
#[component]
pub fn CompareFrame(
    side: usize,
    modes: Modes,
    fit: Fit,
    linked: Linked,
    title: String,
    testid: &'static str,
    #[prop(optional)] src: Option<String>,
    #[prop(optional)] srcdoc: Option<String>,
) -> impl IntoView {
    view! {
        <iframe
            class="compare-frame"
            data-testid=testid
            title=title
            sandbox="allow-scripts"
            src=src
            srcdoc=srcdoc
            style=move || format!("{}{}", fit.style(), modes.overlay(side))
            node_ref=linked.frames[side]
            on:load=live(move |_| linked.place(side))
        ></iframe>
    }
}

fn mode_button<V: Copy + PartialEq + Send + Sync + 'static>(
    signal: RwSignal<V>,
    v: V,
    label: &'static str,
    testid: &'static str,
) -> impl IntoView {
    view! {
        <button
            class="seg"
            role="radio"
            data-testid=testid
            aria-checked=move || (signal.get() == v).to_string()
            tabindex=move || super::focus::roving(signal.get() == v)
            class:active=move || signal.get() == v
            on:click=move |_| signal.set(v)
        >
            {label}
        </button>
    }
}

/// The Side / Overlay / Source tabs, and the overlay's mode and amount.
/// The same test ids in both dialogs (`compare-tab-side`, …).
#[component]
pub fn ModeBar(modes: Modes) -> impl IntoView {
    view! {
        <div class="segmented small" role="radiogroup" aria-label=t(T::CompareAs)
            on:keydown=move |ev| super::focus::group_keys(&ev, true)>
            {mode_button(modes.view, View::Side, t(T::SideBySide), "compare-tab-side")}
            {mode_button(modes.view, View::Overlay, t(T::Overlay), "compare-tab-overlay")}
            {mode_button(modes.view, View::Source, t(T::SourceDiff), "compare-tab-source")}
        </div>
        <Show when=move || modes.view.get() == View::Overlay>
            <div class="segmented small" role="radiogroup" aria-label=t(T::OverlayMode)
                on:keydown=move |ev| super::focus::group_keys(&ev, true)>
                {mode_button(modes.over, Over::Split, t(T::CompareSplit), "compare-split")}
                {mode_button(modes.over, Over::Fade, t(T::CompareFade), "compare-fade")}
            </div>
            <label class="compare-amount small">
                {move || if modes.over.get() == Over::Split { t(T::SplitAt) } else { t(T::OpacityOfB) }}
                <input
                    type="range"
                    min="0"
                    max="100"
                    data-testid="compare-amount"
                    prop:value=move || modes.amount.get().to_string()
                    on:input=live(move |ev| modes.amount.set(event_target_value(&ev).parse().unwrap_or(50)))
                />
            </label>
        </Show>
    }
}

/// The slide controls of two decks: one slide for both, and `[` `]`
/// through the slides the diff says changed. Shown for a deck, but on the
/// Source tab.
#[component]
pub fn SlideNav(modes: Modes, linked: Linked) -> impl IntoView {
    view! {
        <Show when=move || linked.deck() && modes.view.get() != View::Source>
            <div class="row compare-slides">
                <button class="icon-btn" aria-label=t(T::PrevSlide) data-tip=t(T::PrevSlide)
                    data-testid="compare-prev" disabled=move || linked.slide.get() == 0
                    on:click=move |_| linked.go(linked.slide.get_untracked().saturating_sub(1))>
                    {icon(Glyph::ChevronLeft)}
                </button>
                <span class="small mono" data-testid="compare-slide">
                    {move || tf(T::SlideOf, &[&(linked.slide.get() + 1).to_string(), &linked.total().to_string()])}
                </span>
                <button class="icon-btn" aria-label=t(T::NextSlide) data-tip=t(T::NextSlide)
                    data-testid="compare-next" disabled=move || { linked.slide.get() + 1 >= linked.total() }
                    on:click=move |_| linked.go(linked.slide.get_untracked() + 1)>
                    {icon(Glyph::ChevronRight)}
                </button>
                <button class="btn small ghost" data-testid="compare-prev-change"
                    disabled=move || !linked.can_jump(false)
                    on:click=move |_| linked.jump(false)>
                    {t(T::PrevChange)}<kbd>"["</kbd>
                </button>
                <button class="btn small ghost" data-testid="compare-next-change"
                    disabled=move || !linked.can_jump(true)
                    on:click=move |_| linked.jump(true)>
                    {t(T::NextChange)}<kbd>"]"</kbd>
                </button>
            </div>
        </Show>
    }
}

/// A line diff of A to B, from either dialog's route.
#[derive(Debug, Clone, PartialEq)]
pub struct LineDiff {
    pub rows: Vec<DiffRow>,
    pub added: u32,
    pub removed: u32,
    pub changed_slides: Option<Vec<u32>>,
    pub approximate: bool,
    pub truncated: bool,
}

impl From<VersionDiffResponse> for LineDiff {
    fn from(d: VersionDiffResponse) -> Self {
        Self {
            rows: d.rows,
            added: d.added,
            removed: d.removed,
            changed_slides: d.changed_slides,
            approximate: d.approximate,
            truncated: d.truncated,
        }
    }
}

impl From<TurnDiffResponse> for LineDiff {
    fn from(d: TurnDiffResponse) -> Self {
        Self {
            rows: d.rows,
            added: d.added,
            removed: d.removed,
            changed_slides: d.changed_slides,
            approximate: d.approximate,
            truncated: d.truncated,
        }
    }
}

fn sign(kind: DiffRowKind) -> &'static str {
    match kind {
        DiffRowKind::Added => "+",
        DiffRowKind::Removed => "\u{2212}",
        DiffRowKind::Same | DiffRowKind::Folded => "",
    }
}

fn row_view(r: DiffRow) -> AnyView {
    let n = |l: Option<u32>| l.map(|l| l.to_string()).unwrap_or_default();
    match r.kind {
        DiffRowKind::Folded => view! {
            <tr class="diff-fold" data-testid="diff-fold">
                <td class="diff-n">{n(r.a_line)}</td>
                <td class="diff-n">{n(r.b_line)}</td>
                <td></td>
                <td>{tf(T::UnchangedLines, &[&r.count.to_string()])}</td>
            </tr>
        }
        .into_any(),
        kind => {
            let class = match kind {
                DiffRowKind::Added => "diff-add",
                DiffRowKind::Removed => "diff-del",
                _ => "diff-same",
            };
            view! {
                <tr class=class data-testid=class>
                    <td class="diff-n">{n(r.a_line)}</td>
                    <td class="diff-n">{n(r.b_line)}</td>
                    <td class="diff-sign" aria-hidden="true">{sign(kind)}</td>
                    <td><code>{r.text}</code></td>
                </tr>
            }
            .into_any()
        }
    }
}

/// The Source tab: the line diff, with its counts and changed slides.
#[component]
pub fn SourceDiff(diff: RwSignal<Option<Result<LineDiff, String>>>) -> impl IntoView {
    move || {
        diff.with(|d| match d {
            None => view! { <p class="empty small">{t(T::Loading)}</p> }.into_any(),
            Some(Err(e)) => view! { <p class="error-text small" role="alert">{e.clone()}</p> }.into_any(),
            Some(Ok(d)) => {
                let rows = d.rows.clone();
                view! {
                    <div class="compare-source" data-testid="compare-source">
                        <p class="small subtle" data-testid="diff-stats">
                            {if d.added == 0 && d.removed == 0 {
                                t(T::NoChanges).to_owned()
                            } else {
                                tf(T::LinesAddedRemoved, &[&d.added.to_string(), &d.removed.to_string()])
                            }}
                            {d.changed_slides.as_ref().filter(|c| !c.is_empty()).map(|c| {
                                let list = c.iter().map(|i| (i + 1).to_string()).collect::<Vec<_>>().join(", ");
                                view! { " · " {tf(T::ChangedSlides, &[&list])} }
                            })}
                        </p>
                        {d.truncated.then(|| view! { <p class="small subtle">{tf(T::DiffTruncated, &[&rows.len().to_string()])}</p> })}
                        {d.approximate.then(|| view! { <p class="small subtle">{t(T::DiffApproximate)}</p> })}
                        <div class="diff-scroll" tabindex="0" role="region" aria-label=t(T::SourceDiff)>
                            <table class="diff mono">
                                <tbody>{rows.into_iter().map(row_view).collect_view()}</tbody>
                            </table>
                        </div>
                    </div>
                }
                .into_any()
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brackets_step_through_the_changed_slides() {
        let changed = [1, 4, 6];
        assert_eq!(next_change(&changed, 0, true), Some(1));
        assert_eq!(next_change(&changed, 4, true), Some(6));
        assert_eq!(next_change(&changed, 6, true), None);
        assert_eq!(next_change(&changed, 4, false), Some(1));
        assert_eq!(next_change(&changed, 1, false), None);
        assert_eq!(next_change(&[], 3, true), None);
    }

    #[test]
    fn a_shorter_deck_stopped_at_its_last_slide_is_in_step() {
        assert!(in_step(2, 3, 5));
        assert!(in_step(4, 8, 4));
        assert!(!in_step(3, 8, 4));
        assert!(!in_step(1, 3, 5));
    }

    #[test]
    fn a_frame_on_its_way_is_heard_only_when_it_answers() {
        assert!(settled(None, None));
        assert!(settled(None, Some(3)));
        assert!(settled(Some(4), Some(4)));
        // Where it was before the move, and the answer to the move before.
        assert!(!settled(Some(4), None));
        assert!(!settled(Some(4), Some(3)));
    }

    /// #599: the frames lay out at the Studio's device width, scaled down
    /// to the box and never up; Desktop as the preview, 1280 at least.
    #[test]
    fn frames_lay_out_at_the_device_width_scaled_to_fit() {
        assert_eq!(fit(Some(390), 600.0), (390.0, 1.0));
        assert_eq!(fit(Some(820), 410.0), (820.0, 0.5));
        assert_eq!(fit(None, 640.0), (1280.0, 0.5));
        assert_eq!(fit(None, 1600.0), (1600.0, 1.0));
        // Not measured: drawn as it is until it is.
        assert_eq!(fit(Some(390), 0.0), (390.0, 1.0));
        // A phone centred in a wider box, as tall as the box.
        let s = fit_style(Some(390), (600.0, 500.0));
        assert!(
            s.contains("width:390px") && s.contains("left:105.00px"),
            "{s}"
        );
        assert!(
            s.contains("height:500.00px") && s.contains("scale(1.0000)"),
            "{s}"
        );
        // From the left in a right-to-left page too.
        assert!(s.contains("right:auto"), "{s}");
        let s = fit_style(None, (640.0, 400.0));
        assert!(
            s.contains("width:1280px") && s.contains("height:800.00px"),
            "{s}"
        );
    }
}
