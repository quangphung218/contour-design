//! The app's one tooltip. Any element with `data-tip` shows its text in a
//! single `position: fixed` box at the top of the page (`div.tooltip`, a
//! child of `body`, or of the element shown fullscreen while one is: see
//! [`lift`]), so no scroller or clipped bar cuts it: a `::after` inside
//! the sidebar's page list or the tab bar was cut there (#426).
//!
//! The listeners sit once on the document and the window ([`install`]);
//! no element gets one of its own. `data-tip-pos` picks the side:
//! below and centred (none), `right`, `top`, or `left` (below, its right
//! edge on the button's: the tip runs left, for buttons at a right edge).
//! A tip that would leave the window shows on the other side, then is
//! kept inside it ([`place`]).
//!
//! It shows 350 ms after the pointer comes over the element, or at once
//! for a keyboard focus (`:focus-visible`), and fades in. It goes when the
//! pointer or the focus leaves, on a scroll, Esc, a resize or the window
//! losing focus. An element whose menu or popover is open
//! (`aria-expanded="true"`) shows none. The tip is only a picture of the
//! name: it is `aria-hidden`, and the element keeps its `aria-label` or
//! visible text.

use std::cell::RefCell;

/// A box in window coordinates (CSS px).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

/// Where `data-tip-pos` asks for the tip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pos {
    Below,
    Top,
    Right,
    /// Below, its right edge on the element's: it runs to the left.
    Left,
}

impl Pos {
    pub fn parse(value: Option<&str>) -> Self {
        match value {
            Some("top") => Self::Top,
            Some("right") => Self::Right,
            Some("left") => Self::Left,
            _ => Self::Below,
        }
    }
}

/// The side the tip ended on, for the direction it fades in from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Below,
    Above,
    Right,
    Left,
}

impl Side {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Below => "below",
            Self::Above => "above",
            Self::Right => "right",
            Self::Left => "left",
        }
    }
}

/// Space between the element and its tip, above or below it.
const GAP: f64 = 6.0;
/// Space between the element and its tip, beside it.
const SIDE_GAP: f64 = 8.0;
/// The tip keeps this far from the window's edges.
const EDGE: f64 = 4.0;

/// Where a tip of `size` (width, height) goes for `anchor` in a window of
/// `view` (width, height): its top-left corner and the side it is on.
pub fn place(anchor: Rect, size: (f64, f64), view: (f64, f64), pos: Pos) -> (f64, f64, Side) {
    let (w, h) = size;
    let (vw, vh) = view;
    let below = anchor.bottom + GAP;
    let above = anchor.top - GAP - h;
    let fits_below = below + h <= vh - EDGE;
    let fits_above = above >= EDGE;
    // Below unless only above fits; above unless only below fits.
    let under = |prefer_above: bool| {
        if (prefer_above && (fits_above || !fits_below))
            || (!prefer_above && !fits_below && fits_above)
        {
            (above, Side::Above)
        } else {
            (below, Side::Below)
        }
    };
    let centre = (anchor.left + anchor.right) / 2.0 - w / 2.0;
    let (x, y, side) = match pos {
        Pos::Below | Pos::Top => {
            let (y, side) = under(pos == Pos::Top);
            (centre, y, side)
        }
        Pos::Left => {
            let (y, side) = under(false);
            (anchor.right - w, y, side)
        }
        Pos::Right => {
            let middle = (anchor.top + anchor.bottom) / 2.0 - h / 2.0;
            let right = anchor.right + SIDE_GAP;
            let left = anchor.left - SIDE_GAP - w;
            if right + w <= vw - EDGE {
                (right, middle, Side::Right)
            } else if left >= EDGE {
                (left, middle, Side::Left)
            } else {
                let (y, side) = under(false);
                (centre, y, side)
            }
        }
    };
    // Kept inside the window; one wider or taller than it starts at its edge.
    let x = x.min(vw - EDGE - w).max(EDGE);
    let y = y.min(vh - EDGE - h).max(EDGE);
    (x, y, side)
}

/// What the tip does after an event.
#[derive(Debug, PartialEq, Eq)]
pub enum Change<E> {
    Keep,
    /// Shows this element's tip, after the pointer's delay (`true`) or at once.
    Show(E, bool),
    Hide,
}

/// Which element's tip shows. As `:hover` or `:focus-visible` did, it is
/// that of the element under the pointer or the one focused by keyboard:
/// the last one to come wins, and when it goes the other one shows again.
#[derive(Debug)]
pub struct Target<E> {
    hovered: Option<E>,
    focused: Option<E>,
    shown: Option<E>,
}

impl<E: Clone + PartialEq> Target<E> {
    pub const fn new() -> Self {
        Self {
            hovered: None,
            focused: None,
            shown: None,
        }
    }

    pub fn shown(&self) -> Option<&E> {
        self.shown.as_ref()
    }

    /// The pointer is now over `el` (or over no element with a tip).
    pub fn hover(&mut self, el: Option<E>) -> Change<E> {
        if self.hovered == el {
            return Change::Keep;
        }
        self.hovered.clone_from(&el);
        match el {
            Some(el) => self.to(el, true),
            None => self.fall_back(),
        }
    }

    /// The keyboard focus is now on `el` (or on no element with a tip).
    pub fn focus(&mut self, el: Option<E>) -> Change<E> {
        if self.focused == el {
            return Change::Keep;
        }
        self.focused.clone_from(&el);
        match el {
            Some(el) => self.to(el, false),
            None => self.fall_back(),
        }
    }

    /// `el` left the page.
    pub fn gone(&mut self, el: &E) -> Change<E> {
        if self.hovered.as_ref() == Some(el) {
            self.hovered = None;
        }
        if self.focused.as_ref() == Some(el) {
            self.focused = None;
        }
        if self.shown.as_ref() != Some(el) {
            return Change::Keep;
        }
        // `shown` still holds it: the other one shows, or it hides.
        self.fall_back()
    }

    /// Esc, a scroll, a resize: no tip until the pointer or focus moves on.
    pub fn dismiss(&mut self) -> Change<E> {
        self.hovered = None;
        self.focused = None;
        match self.shown.take() {
            Some(_) => Change::Hide,
            None => Change::Keep,
        }
    }

    fn to(&mut self, el: E, wait: bool) -> Change<E> {
        if self.shown.as_ref() == Some(&el) {
            return Change::Keep;
        }
        self.shown = Some(el.clone());
        Change::Show(el, wait)
    }

    fn fall_back(&mut self) -> Change<E> {
        match self.hovered.clone().or_else(|| self.focused.clone()) {
            Some(el) => self.to(el, false),
            None => match self.shown.take() {
                Some(_) => Change::Hide,
                None => Change::Keep,
            },
        }
    }
}

/// How long the pointer rests on an element before its tip shows.
const DELAY_MS: u32 = 350;

struct Layer {
    tip: web_sys::HtmlElement,
    observer: web_sys::MutationObserver,
    target: Target<web_sys::Element>,
    /// The pointer's delay; dropping it cancels it.
    wait: Option<gloo_timers::callback::Timeout>,
    /// The delay is over: the tip shows, and follows changes to its element.
    due: bool,
}

thread_local! {
    static LAYER: RefCell<Option<Layer>> = const { RefCell::new(None) };
}

/// Adds the tooltip box and the app's tooltip listeners, once for the page.
pub fn install() {
    if LAYER.with(|l| l.borrow().is_none()) {
        let _ = listen::install();
    }
}

/// Runs `f` on the target and carries out what it says.
fn change(f: impl FnOnce(&mut Target<web_sys::Element>) -> Change<web_sys::Element>) {
    let now = LAYER.with(|l| {
        let mut l = l.borrow_mut();
        let layer = l.as_mut()?;
        match f(&mut layer.target) {
            Change::Keep => None,
            Change::Hide => {
                layer.wait = None;
                layer.due = false;
                layer.observer.disconnect();
                let _ = layer.tip.class_list().remove_1("shown");
                None
            }
            Change::Show(el, wait) => {
                let _ = layer.tip.class_list().remove_1("shown");
                observe(&layer.observer, &el);
                layer.due = !wait;
                layer.wait = wait.then(|| {
                    gloo_timers::callback::Timeout::new(DELAY_MS, || {
                        LAYER.with(|l| {
                            if let Some(layer) = l.borrow_mut().as_mut() {
                                layer.due = true;
                            }
                        });
                        render();
                    })
                });
                (!wait).then_some(())
            }
        }
    });
    if now.is_some() {
        render();
    }
}

/// Watches the element whose tip shows: it leaves the page, opens its
/// menu, changes its text or side.
fn observe(observer: &web_sys::MutationObserver, el: &web_sys::Element) {
    observer.disconnect();
    let attrs = web_sys::MutationObserverInit::new();
    attrs.set_attributes(true);
    attrs.set_attribute_filter(&js_sys::Array::of3(
        &"aria-expanded".into(),
        &"data-tip".into(),
        &"data-tip-pos".into(),
    ));
    let _ = observer.observe_with_options(el, &attrs);
    if let Some(body) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.body())
    {
        let tree = web_sys::MutationObserverInit::new();
        tree.set_child_list(true);
        tree.set_subtree(true);
        let _ = observer.observe_with_options(&body, &tree);
    }
}

/// Puts the tip in the element shown fullscreen (a deck's Present,
/// `deck.rs`), else back in `body`. The browser draws only the fullscreen
/// element's own tree over the page (the top layer): a tip in `body`
/// would be under it, whatever its `z-index`. That element fills the
/// window from 0,0, so the tip's window coordinates hold in it.
fn lift(tip: &web_sys::HtmlElement) {
    let Some(doc) = web_sys::window().and_then(|w| w.document()) else {
        return;
    };
    let Some(host) = doc
        .fullscreen_element()
        .or_else(|| doc.body().map(Into::into))
    else {
        return;
    };
    let here = tip.parent_element();
    if here.as_ref() != Some(&host) {
        let _ = host.append_child(tip);
    }
}

/// Shows the tip of the target's element where it fits, once its delay is
/// over, or hides it while its menu is open or it has no text. An element
/// gone from the page hands over to the other one, if any.
fn render() {
    let gone = LAYER.with(|l| {
        let l = l.borrow();
        let layer = l.as_ref()?;
        let el = layer.target.shown()?;
        if !layer.due {
            return None;
        }
        if !el.is_connected() {
            return Some(el.clone());
        }
        let tip = &layer.tip;
        let text = el.get_attribute("data-tip").unwrap_or_default();
        let open = el.get_attribute("aria-expanded").as_deref() == Some("true");
        if open || text.trim().is_empty() {
            let _ = tip.class_list().remove_1("shown");
            return None;
        }
        lift(tip);
        // Only a new text: the tip sits in the body the observer watches.
        if tip.text_content().as_deref() != Some(text.as_str()) {
            tip.set_text_content(Some(&text));
        }
        let r = el.get_bounding_client_rect();
        let anchor = Rect {
            left: r.left(),
            top: r.top(),
            right: r.right(),
            bottom: r.bottom(),
        };
        let size = (
            f64::from(tip.offset_width()),
            f64::from(tip.offset_height()),
        );
        let view = web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.document_element())
            .map_or((0.0, 0.0), |d| {
                (f64::from(d.client_width()), f64::from(d.client_height()))
            });
        let pos = Pos::parse(el.get_attribute("data-tip-pos").as_deref());
        let (x, y, side) = place(anchor, size, view, pos);
        let style = tip.style();
        let _ = style.set_property("left", &format!("{x}px"));
        let _ = style.set_property("top", &format!("{y}px"));
        let _ = tip.set_attribute("data-side", side.as_str());
        let _ = tip.class_list().add_1("shown");
        None
    });
    if let Some(el) = gone {
        change(|t| t.gone(&el));
    }
}

mod listen {
    use super::{LAYER, Layer, Target, change, render};
    use wasm_bindgen::JsCast;
    use wasm_bindgen::closure::Closure;

    type Handler = Closure<dyn FnMut(web_sys::Event)>;

    fn on(
        target: &web_sys::EventTarget,
        kind: &str,
        capture: bool,
        f: impl FnMut(web_sys::Event) + 'static,
    ) {
        let f = Handler::new(f);
        let _ = target.add_event_listener_with_callback_and_bool(
            kind,
            f.as_ref().unchecked_ref(),
            capture,
        );
        // For the page's life: the app's one set of tooltip listeners.
        f.forget();
    }

    /// The element `target` (or one around it) whose tip it shows.
    fn tipped(target: Option<&web_sys::EventTarget>) -> Option<web_sys::Element> {
        target?
            .dyn_ref::<web_sys::Element>()?
            .closest("[data-tip]")
            .ok()
            .flatten()
    }

    /// The pointer moved from one element to another, the pointer itself
    /// not a finger (a tap has no hover).
    fn moved(
        e: &web_sys::Event,
    ) -> Option<(Option<web_sys::EventTarget>, Option<web_sys::EventTarget>)> {
        let e = e.dyn_ref::<web_sys::PointerEvent>()?;
        (e.pointer_type() != "touch").then(|| (e.target(), e.related_target()))
    }

    pub fn install() -> Option<()> {
        let window = web_sys::window()?;
        let doc = window.document()?;
        let body = doc.body()?;
        let tip: web_sys::HtmlElement = doc.create_element("div").ok()?.dyn_into().ok()?;
        tip.set_class_name("tooltip");
        let _ = tip.set_attribute("aria-hidden", "true");
        let _ = tip.set_attribute("data-testid", "tooltip");
        body.append_child(&tip).ok()?;
        let changed = Closure::<dyn FnMut()>::new(render);
        let observer = web_sys::MutationObserver::new(changed.as_ref().unchecked_ref()).ok()?;
        changed.forget();
        LAYER.with(|l| {
            *l.borrow_mut() = Some(Layer {
                tip,
                observer,
                target: Target::new(),
                wait: None,
                due: false,
            });
        });

        // Over an element, or from one to another. A move between an
        // element and what is inside it (its icon) changes nothing.
        on(&doc, "pointerover", false, |e| {
            let Some((to, from)) = moved(&e) else { return };
            let el = tipped(to.as_ref());
            if el.is_some() && el == tipped(from.as_ref()) {
                return;
            }
            change(|t| t.hover(el));
        });
        on(&doc, "pointerout", false, |e| {
            let Some((from, to)) = moved(&e) else { return };
            let el = tipped(to.as_ref());
            if el.is_some() && el == tipped(from.as_ref()) {
                return;
            }
            change(|t| t.hover(el));
        });
        // A keyboard focus shows the element's own tip at once, as
        // `:focus-visible` did; a click's focus does not.
        on(&doc, "focusin", false, |e| {
            let el = e
                .target()
                .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
                .filter(|el| {
                    el.has_attribute("data-tip") && el.matches(":focus-visible").unwrap_or(false)
                });
            change(|t| t.focus(el));
        });
        // The focus left for nothing (the page, another window); a move to
        // another element is its `focusin`.
        on(&doc, "focusout", false, |e| {
            if e.dyn_ref::<web_sys::FocusEvent>()
                .is_none_or(|f| f.related_target().is_none())
            {
                change(|t| t.focus(None));
            }
        });
        // A scroll box that holds the element: it moved from under its tip.
        // Another one scrolling (the chat following a run) leaves it.
        on(&doc, "scroll", true, |e| {
            let Some(scroller) = e.target().and_then(|t| t.dyn_into::<web_sys::Node>().ok()) else {
                return;
            };
            let holds = LAYER.with(|l| {
                l.borrow()
                    .as_ref()
                    .and_then(|l| l.target.shown())
                    .is_some_and(|el| scroller.contains(Some(el)))
            });
            if holds {
                change(Target::dismiss);
            }
        });
        // On the window in the capture phase, before a menu's Esc, which
        // stops the key there (`menu_scrim::close_on_escape`).
        on(&window, "keydown", true, |e| {
            if e.dyn_ref::<web_sys::KeyboardEvent>()
                .is_some_and(|k| k.key() == "Escape")
            {
                change(Target::dismiss);
            }
        });
        on(&window, "resize", false, |_| change(Target::dismiss));
        on(&window, "blur", false, |_| change(Target::dismiss));
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: (f64, f64) = (1000.0, 800.0);
    const TIP: (f64, f64) = (100.0, 24.0);

    fn rect(left: f64, top: f64, w: f64, h: f64) -> Rect {
        Rect {
            left,
            top,
            right: left + w,
            bottom: top + h,
        }
    }

    #[test]
    fn each_side_sits_where_it_asks_when_it_fits() {
        let a = rect(400.0, 300.0, 40.0, 40.0);
        assert_eq!(place(a, TIP, VIEW, Pos::Below), (370.0, 346.0, Side::Below));
        assert_eq!(place(a, TIP, VIEW, Pos::Top), (370.0, 270.0, Side::Above));
        assert_eq!(place(a, TIP, VIEW, Pos::Right), (448.0, 308.0, Side::Right));
        assert_eq!(place(a, TIP, VIEW, Pos::Left), (340.0, 346.0, Side::Below));
    }

    #[test]
    fn a_tip_that_would_leave_the_window_goes_to_the_other_side() {
        // Bottom edge: below turns above.
        let low = rect(400.0, 760.0, 40.0, 30.0);
        assert_eq!(place(low, TIP, VIEW, Pos::Below).2, Side::Above);
        assert_eq!(place(low, TIP, VIEW, Pos::Left).2, Side::Above);
        // Top edge: above turns below.
        let high = rect(400.0, 4.0, 40.0, 20.0);
        assert_eq!(place(high, TIP, VIEW, Pos::Top).2, Side::Below);
        // Right edge: right turns left.
        let right = rect(940.0, 300.0, 40.0, 40.0);
        assert_eq!(
            place(right, TIP, VIEW, Pos::Right),
            (832.0, 308.0, Side::Left)
        );
        // Neither side has room: below it.
        let wide = rect(0.0, 300.0, 1000.0, 40.0);
        assert_eq!(place(wide, TIP, VIEW, Pos::Right).2, Side::Below);
    }

    #[test]
    fn a_tip_is_kept_inside_the_window() {
        // Centred under a button at the left edge, it would start at -30.
        assert_eq!(
            place(rect(0.0, 100.0, 40.0, 40.0), TIP, VIEW, Pos::Below).0,
            4.0
        );
        // Centred under a button at the right edge.
        assert_eq!(
            place(rect(960.0, 100.0, 40.0, 40.0), TIP, VIEW, Pos::Below).0,
            896.0
        );
        // Beside a button cut by the window's foot.
        assert_eq!(
            place(rect(10.0, 790.0, 40.0, 40.0), TIP, VIEW, Pos::Right).1,
            772.0
        );
        // Wider than the window: from its left edge.
        assert_eq!(
            place(
                rect(400.0, 100.0, 40.0, 40.0),
                (2000.0, 24.0),
                VIEW,
                Pos::Below
            )
            .0,
            4.0
        );
    }

    #[test]
    fn a_tip_where_neither_above_nor_below_fits_stays_below() {
        let tall = (100.0, 790.0);
        assert_eq!(
            place(rect(400.0, 300.0, 40.0, 40.0), tall, VIEW, Pos::Below).2,
            Side::Below
        );
        assert_eq!(
            place(rect(400.0, 300.0, 40.0, 40.0), tall, VIEW, Pos::Top).2,
            Side::Above
        );
    }

    #[test]
    fn data_tip_pos_reads_its_four_values() {
        assert_eq!(Pos::parse(None), Pos::Below);
        assert_eq!(Pos::parse(Some("top")), Pos::Top);
        assert_eq!(Pos::parse(Some("right")), Pos::Right);
        assert_eq!(Pos::parse(Some("left")), Pos::Left);
        assert_eq!(Pos::parse(Some("other")), Pos::Below);
    }

    // The target: "A", "B" stand for elements with a tip.
    use Change::{Hide, Keep, Show};

    #[test]
    fn the_pointer_shows_a_tip_after_its_delay_and_leaving_hides_it() {
        let mut t = Target::new();
        assert_eq!(t.hover(Some("A")), Show("A", true));
        // Over its icon: still over A (the listener maps it to A).
        assert_eq!(t.hover(Some("A")), Keep);
        assert_eq!(t.hover(Some("B")), Show("B", true));
        assert_eq!(t.hover(None), Hide);
        assert_eq!(t.hover(None), Keep);
    }

    #[test]
    fn a_keyboard_focus_shows_at_once_and_stays_while_the_pointer_moves_elsewhere() {
        let mut t = Target::new();
        assert_eq!(t.focus(Some("A")), Show("A", false));
        // The pointer crosses the page over nothing with a tip.
        assert_eq!(t.hover(None), Keep);
        assert_eq!(t.shown(), Some(&"A"));
        assert_eq!(t.focus(None), Hide);
    }

    #[test]
    fn hover_and_focus_the_last_one_wins_and_the_other_comes_back() {
        // Focus A, then hover B: B (after its delay); off B, A again at once.
        let mut t = Target::new();
        t.focus(Some("A"));
        assert_eq!(t.hover(Some("B")), Show("B", true));
        assert_eq!(t.hover(None), Show("A", false));
        // Hover A, then Tab to B: B at once; off A, B stays.
        let mut t = Target::new();
        t.hover(Some("A"));
        assert_eq!(t.focus(Some("B")), Show("B", false));
        assert_eq!(t.hover(None), Keep);
        assert_eq!(t.shown(), Some(&"B"));
        // Hover and focus on the same element: it stays until both left.
        let mut t = Target::new();
        t.hover(Some("A"));
        assert_eq!(t.focus(Some("A")), Keep);
        assert_eq!(t.hover(None), Keep);
        assert_eq!(t.focus(None), Hide);
    }

    #[test]
    fn esc_hides_the_tip_until_the_pointer_or_focus_moves_on() {
        for by_pointer in [true, false] {
            let mut t = Target::new();
            if by_pointer {
                t.hover(Some("A"));
            } else {
                t.focus(Some("A"));
            }
            assert_eq!(t.dismiss(), Hide);
            assert_eq!(t.shown(), None);
            assert_eq!(t.dismiss(), Keep);
            assert_eq!(t.hover(Some("B")), Show("B", true));
        }
        // Back onto the same element after leaving it: shown again.
        let mut t = Target::new();
        t.hover(Some("A"));
        t.dismiss();
        assert_eq!(t.hover(Some("A")), Show("A", true));
    }

    #[test]
    fn an_element_gone_from_the_page_hands_over_to_the_other_one() {
        let mut t = Target::new();
        t.focus(Some("A"));
        t.hover(Some("B"));
        assert_eq!(t.gone(&"B"), Show("A", false));
        assert_eq!(t.gone(&"A"), Hide);
        // One not shown goes quietly, and does not come back.
        let mut t = Target::new();
        t.focus(Some("A"));
        t.hover(Some("B"));
        assert_eq!(t.gone(&"A"), Keep);
        assert_eq!(t.hover(None), Hide);
    }
}
