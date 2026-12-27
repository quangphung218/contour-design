//! Focus for floating menus, panels and modal dialogs: it moves in when one
//! opens, stays inside a modal dialog while it is open, and goes back to
//! the control that opened it when it closes.

use leptos::html::ElementType;
use leptos::prelude::*;
use send_wrapper::SendWrapper;
use wasm_bindgen::JsCast;

/// The first enabled item of a menu or popover.
pub const FIRST_ITEM: &str = "[role^=menuitem]:not(:disabled), button:not(:disabled), input:not([type=hidden]):not(:disabled), select:not(:disabled), textarea:not(:disabled), [tabindex]:not([tabindex='-1'])";

/// The first item of `menu` ([`FIRST_ITEM`]) that the layout shows: one that
/// it hides (a narrow pane's extra, #566) takes no focus.
#[must_use]
pub fn first_item(menu: &web_sys::Element) -> Option<web_sys::Element> {
    let all = menu.query_selector_all(FIRST_ITEM).ok()?;
    (0..all.length())
        .filter_map(|i| all.item(i)?.dyn_into::<web_sys::HtmlElement>().ok())
        .find(|e| e.offset_parent().is_some())
        .map(Into::into)
}

/// Call in the component that renders `node` while the menu or panel is
/// open. Once `node` mounts, focus moves to what `target` picks from it
/// (`None` focuses `node`, which then needs `tabindex="-1"`). When the
/// component unmounts and focus was left on nothing, it goes back to the
/// element that had it before.
pub fn focus_while_open<E>(
    node: NodeRef<E>,
    target: fn(&web_sys::Element) -> Option<web_sys::Element>,
) where
    E: ElementType + 'static,
    E::Output: JsCast + Clone + 'static,
{
    return_focus_on_cleanup();
    Effect::new(move |_| {
        let Some(el) = node.get() else {
            return;
        };
        let el: web_sys::Element = el.unchecked_into();
        after_render(move || {
            let to = target(&el).unwrap_or(el);
            if let Ok(to) = to.dyn_into::<web_sys::HtmlElement>() {
                let _ = to.focus();
            }
        });
    });
}

/// Focuses `node` each time it mounts: a field shown later (a sketch
/// label, a rename box). Use this, not the HTML `autofocus` attribute,
/// which a document honours once (QA-094): the second field built after
/// a page load would not get the focus.
pub fn focus_on_mount<E>(node: NodeRef<E>)
where
    E: ElementType + 'static,
    E::Output: JsCast + Clone + 'static,
{
    Effect::new(move |_| {
        if let Some(el) = node.get()
            && let Ok(el) = el
                .unchecked_into::<web_sys::Element>()
                .dyn_into::<web_sys::HtmlElement>()
        {
            let _ = el.focus();
        }
    });
}

/// On the next frame (once a view rebuilt from a signal set just now is
/// in the page), focuses the element with `data-testid` `testid`, if any:
/// a form opened again on new content (Reload) takes the focus back to
/// its text.
pub fn focus_testid_next_frame(testid: &'static str) {
    request_animation_frame(move || {
        if let Some(el) = document()
            .query_selector(&format!("[data-testid=\"{testid}\"]"))
            .ok()
            .flatten()
            .and_then(|el| el.dyn_into::<web_sys::HtmlElement>().ok())
        {
            let _ = el.focus();
        }
    });
}

/// On the next frame (once a view swapped from a signal set just now is
/// in the page), focuses `prefer` inside `node`, or else its first item
/// ([`FIRST_ITEM`]): a menu whose items were swapped for others (the
/// composer's "+" opening a list) keeps the focus in it, not on the body.
pub fn focus_next_frame_in(node: NodeRef<leptos::html::Div>, prefer: &'static str) {
    let Some(el) = node.get_untracked() else {
        return;
    };
    let el: web_sys::Element = el.into();
    request_animation_frame(move || {
        let pick = |sel: &str| el.query_selector(sel).ok().flatten();
        if let Some(to) = pick(prefer).or_else(|| pick(FIRST_ITEM))
            && let Ok(to) = to.dyn_into::<web_sys::HtmlElement>()
        {
            let _ = to.focus();
        }
    });
}

/// Call in a component that takes the focus while it is shown: when it
/// unmounts and focus was left on nothing, it goes back to the element
/// that had it when the component mounted.
///
/// An opener that is gone by then (a menu item that closed its menu, the
/// command palette's field once Quick open ran) hands the focus on to
/// what opened it: the menu's button, or the dialog's own opener.
pub fn return_focus_on_cleanup() {
    return_focus_to(opener_now());
}

/// The element with the focus now and where the focus goes if it is gone
/// later ([`fallback_for`]).
fn opener_now() -> Opener {
    let opener = document().active_element();
    let fallback = opener.as_ref().and_then(fallback_for);
    (opener, fallback)
}

/// An element that had the focus, and where it goes if that one is gone.
type Opener = (Option<web_sys::Element>, Option<web_sys::Element>);

fn return_focus_to(opener: Opener) {
    let opener = SendWrapper::new(opener);
    on_cleanup(move || {
        let (opener, fallback) = opener.take();
        after_render(move || {
            let doc = document();
            let lost = doc
                .active_element()
                .is_none_or(|a| doc.body().is_some_and(|b| *b == a));
            let to = [opener, fallback]
                .into_iter()
                .flatten()
                .find(|o| o.is_connected());
            if let Some(o) = to.filter(|_| lost)
                && let Ok(o) = o.dyn_into::<web_sys::HtmlElement>()
            {
                let _ = o.focus();
            }
        });
    });
}

/// Where the focus goes back to when `el` is gone: the button of the
/// menu `el` is an item of (the `[aria-expanded]` beside the menu), or the
/// opener of the modal dialog `el` is in.
fn fallback_for(el: &web_sys::Element) -> Option<web_sys::Element> {
    if let Some(menu) = el.closest("[role=menu]").ok().flatten() {
        return menu_button_of(&menu);
    }
    LAYER_OPENERS.with(|l| {
        l.borrow()
            .iter()
            .rev()
            .find(|(overlay, _)| overlay.contains(Some(el)))
            .and_then(|(_, (opener, fallback))| {
                [opener, fallback]
                    .into_iter()
                    .flatten()
                    .find(|o| o.is_connected())
                    .cloned()
            })
    })
}

/// The button that opens `menu`: the `[aria-expanded]` beside it.
fn menu_button_of(menu: &web_sys::Element) -> Option<web_sys::Element> {
    menu.parent_element()?
        .query_selector(":scope > [aria-expanded]")
        .ok()
        .flatten()
}

/// Call first in the handler of a menu item that closes its menu and
/// opens a modal dialog (`ev` is the item's click): the focus goes to the
/// menu's button while the item is still in the page. The menu goes
/// before the dialog mounts, so the dialog would find the focus on the
/// body and Esc there would leave it there; it now takes the button as
/// its opener and gives the focus back to it, as in the WAI-ARIA menu
/// button pattern. A row's "…" button that shows on hover only is
/// transparent, not hidden: it takes the focus.
pub fn to_menu_button(ev: &web_sys::Event) {
    if let Some(button) = ev
        .current_target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        .and_then(|item| item.closest("[role=menu]").ok().flatten())
        .and_then(|menu| menu_button_of(&menu))
        .and_then(|b| b.dyn_into::<web_sys::HtmlElement>().ok())
    {
        let _ = button.focus();
    }
}

thread_local! {
    /// Each open modal's overlay and who opened it, for a dialog opened from
    /// inside it (the quick switcher from the palette).
    static LAYER_OPENERS: std::cell::RefCell<Vec<(web_sys::Element, Opener)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Runs `f` once the DOM settled; touches only elements, so it also runs
/// after the component went (focus goes back on cleanup).
fn after_render(f: impl FnOnce() + 'static) {
    super::tasks::detached(async move {
        gloo_timers::future::TimeoutFuture::new(0).await;
        f();
    });
}

/// Arrow keys (and Home, End) inside a tab list or radio group: focus the
/// next `[role=tab]` or `[role=radio]` of the group the handler sits on,
/// as in the WAI-ARIA tabs and radio group patterns. With `select` the
/// focused item is also picked (a click), so selection follows focus.
pub fn group_keys(ev: &web_sys::KeyboardEvent, select: bool) {
    if ev.alt_key() {
        return; // another command: Alt+Up in Edit
    }
    let element =
        |t: Option<web_sys::EventTarget>| t.and_then(|t| t.dyn_into::<web_sys::Element>().ok());
    let (Some(group), Some(from)) = (element(ev.current_target()), element(ev.target())) else {
        return;
    };
    let Ok(found) = group.query_selector_all("[role=tab], [role=radio]") else {
        return;
    };
    let items: Vec<web_sys::HtmlElement> = (0..found.length())
        .filter_map(|i| found.item(i)?.dyn_into().ok())
        .filter(|e: &web_sys::HtmlElement| !e.has_attribute("disabled"))
        .collect();
    let Some(at) = items.iter().position(|t| **t == from) else {
        return;
    };
    let Some(next) = next_index(&ev.key(), at, items.len()) else {
        return;
    };
    ev.prevent_default();
    let _ = items[next].focus();
    if select {
        items[next].click();
    }
}

/// Up, Down, Home and End inside an open menu (the handler on the menu):
/// focus the next of its `items` (a selector), wrapping, as in the WAI-ARIA
/// menu pattern. A `<select>` keeps its own arrows, unless it is marked
/// `data-menu-arrows`: then Up and Down go on to the item beside it, and
/// Alt+Down (or Space) opens its list. Tab still leaves.
pub fn menu_keys(ev: &web_sys::KeyboardEvent, items: &str) {
    let key = ev.key();
    if !is_menu_key(&key) {
        return;
    }
    let element =
        |t: Option<web_sys::EventTarget>| t.and_then(|t| t.dyn_into::<web_sys::Element>().ok());
    let (Some(menu), Some(from)) = (element(ev.current_target()), element(ev.target())) else {
        return;
    };
    // A modal dialog opened from an item (the "+" menu's folder dialog)
    // sits inside the menu: its keys are its own.
    if in_modal_inside(&from, &menu) {
        return;
    }
    // Home and End move the caret in a text field (the "+" menu's search).
    if matches!(key.as_str(), "Home" | "End") && is_text_field(&from) {
        return;
    }
    if from.tag_name().eq_ignore_ascii_case("select")
        && key != "Home"
        && key != "End"
        && (ev.alt_key() || !from.has_attribute("data-menu-arrows"))
    {
        return;
    }
    let Ok(found) = menu.query_selector_all(items) else {
        return;
    };
    // An item the layout hides (a narrow pane's extra, #566) is not one.
    let items: Vec<web_sys::HtmlElement> = (0..found.length())
        .filter_map(|i| found.item(i)?.dyn_into().ok())
        .filter(|e: &web_sys::HtmlElement| !e.has_attribute("disabled"))
        .filter(|e: &web_sys::HtmlElement| e.offset_parent().is_some())
        .collect();
    let at = items.iter().position(|t| **t == from);
    let next = match at {
        Some(at) => next_index(&key, at, items.len()),
        // Focus on the menu itself: Down or Home goes to the first item.
        None if !items.is_empty() => Some(if key == "ArrowUp" || key == "End" {
            items.len() - 1
        } else {
            0
        }),
        None => None,
    };
    if let Some(next) = next {
        ev.prevent_default();
        let _ = items[next].focus();
    }
}

/// Whether `el` is in a modal dialog that sits inside `layer` (a menu
/// whose item opened it): the dialog is the layer on top, its keys its own.
pub fn in_modal_inside(el: &web_sys::Element, layer: &web_sys::Element) -> bool {
    el.closest("[aria-modal=\"true\"]")
        .ok()
        .flatten()
        .is_some_and(|d| d != *layer && layer.contains(Some(&d)))
}

/// Whether `el` takes typed text (Home and End are its caret keys).
fn is_text_field(el: &web_sys::Element) -> bool {
    match el.tag_name().to_ascii_lowercase().as_str() {
        "textarea" => true,
        "input" => text_input_type(&el.get_attribute("type").unwrap_or_default()),
        _ => el.has_attribute("contenteditable"),
    }
}

/// Whether an `<input>` of `kind` (its `type`) is a text field.
fn text_input_type(kind: &str) -> bool {
    matches!(
        kind.to_ascii_lowercase().as_str(),
        "" | "text" | "search" | "email" | "url" | "tel" | "password" | "number"
    )
}

/// The keys [`menu_keys`] handles: Left and Right stay with the page.
fn is_menu_key(key: &str) -> bool {
    matches!(key, "ArrowUp" | "ArrowDown" | "Home" | "End")
}

/// Where an arrow, Home or End key moves from `at` among `len` items
/// (wrapping); `None` for any other key.
fn next_index(key: &str, at: usize, len: usize) -> Option<usize> {
    if len == 0 {
        return None;
    }
    Some(match key {
        "ArrowLeft" | "ArrowUp" => (at + len - 1) % len,
        "ArrowRight" | "ArrowDown" => (at + 1) % len,
        "Home" => 0,
        "End" => len - 1,
        _ => return None,
    })
}

/// Roving tabindex: only the picked item of a group is a Tab stop; the
/// arrows ([`group_keys`]) move between the others.
#[must_use]
pub fn roving(picked: bool) -> &'static str {
    if picked { "0" } else { "-1" }
}

/// Call in the component that renders a modal `dialog` (its parent is the
/// overlay that covers the page): while it is mounted the rest of the page
/// is `inert` ([`ModalStack`]), and once it unmounts focus goes back to the
/// control that had it when the dialog came (call this before the dialog
/// takes the focus). Pair it with [`modal_keys`] on the dialog: the WAI-ARIA
/// modal dialog pattern of `lib_ui::Modal`, the command palette, the quick
/// switcher and the composer's image preview.
///
/// Focus stays in the dialog when the control that has it is turned off
/// (`disabled` while its work runs) or taken away: the dialog takes it,
/// so Esc still reaches it ([`KeepFocus`]).
pub fn modal_while_open(dialog: NodeRef<leptos::html::Div>) -> ModalHandle {
    let opener = opener_now();
    return_focus_to(opener.clone());
    let opener = SendWrapper::new(opener);
    let shown = StoredValue::new(None::<SendWrapper<web_sys::Element>>);
    let keep = StoredValue::new(None::<SendWrapper<KeepFocus>>);
    on_cleanup(move || {
        if let Some(k) = keep.try_update_value(Option::take).flatten() {
            k.observer.disconnect();
        }
        if let Some(overlay) = shown.try_get_value().flatten() {
            ModalStack::close(&overlay);
            LAYER_OPENERS.with(|l| l.borrow_mut().retain(|(o, _)| *o != *overlay));
        }
    });
    Effect::new(move |_| {
        if let Some(el) = dialog.get()
            && let Some(overlay) = el.parent_element()
            && shown.with_value(Option::is_none)
        {
            ModalStack::open(&overlay);
            LAYER_OPENERS.with(|l| l.borrow_mut().push((overlay.clone(), (*opener).clone())));
            keep.set_value(KeepFocus::new(&el, &overlay).map(SendWrapper::new));
            shown.set_value(Some(SendWrapper::new(overlay)));
        }
    });
    ModalHandle { shown }
}

/// Keeps focus in an open modal dialog (#7 of the review table, Compare
/// #608): a focused button turned `disabled` (its work runs), or one taken
/// out of the dialog, drops focus to `<body>`, where no key reaches the
/// dialog and Esc closes nothing. On each such change in the dialog, while
/// it is the modal on top, the dialog takes the focus (`tabindex="-1"`).
/// It runs as a microtask, before [`return_focus_to`] (a task later, only
/// from `<body>`): a menu or popover inside a dialog that closes leaves
/// focus on the dialog, not on its opener. None sits so today.
struct KeepFocus {
    observer: web_sys::MutationObserver,
    _changed: wasm_bindgen::closure::Closure<dyn FnMut(js_sys::Array)>,
}

impl KeepFocus {
    fn new(dialog: &web_sys::HtmlDivElement, overlay: &web_sys::Element) -> Option<Self> {
        let changed = wasm_bindgen::closure::Closure::<dyn FnMut(js_sys::Array)>::new({
            let (dialog, overlay) = (dialog.clone(), overlay.clone());
            move |_: js_sys::Array| {
                let on_top = OPEN_MODALS
                    .with(|m| m.borrow().iter().rev().find(|o| o.is_connected()).cloned())
                    .is_some_and(|top| top == overlay);
                if on_top && focus_lost(&dialog) {
                    let _ = dialog.focus();
                }
            }
        });
        let observer = web_sys::MutationObserver::new(changed.as_ref().unchecked_ref()).ok()?;
        let init = web_sys::MutationObserverInit::new();
        init.set_subtree(true);
        init.set_child_list(true);
        init.set_attribute_filter(&js_sys::Array::of1(&"disabled".into()));
        observer.observe_with_options(dialog, &init).ok()?;
        Some(Self {
            observer,
            _changed: changed,
        })
    }
}

/// Whether focus left `dialog` for nothing: on no element or `<body>`
/// (what had it was taken away), or on a control inside it that is now
/// `disabled` (the browser moves it to `<body>` at the next frame).
fn focus_lost(dialog: &web_sys::Element) -> bool {
    let doc = document();
    match doc.active_element() {
        None => true,
        Some(a) => {
            doc.body()
                .is_some_and(|b| a == *b.unchecked_ref::<web_sys::Element>())
                || (dialog.contains(Some(&a)) && a.matches(":disabled").unwrap_or(false))
        }
    }
}

/// The modal [`modal_while_open`] keeps.
#[derive(Clone, Copy)]
pub struct ModalHandle {
    shown: StoredValue<Option<SendWrapper<web_sys::Element>>>,
}

impl ModalHandle {
    /// Gives the page back now, before the dialog goes: a pick that runs
    /// its action while the dialog closes on the next task (the palette)
    /// reaches a page that is no longer `inert`, and no "a modal is open"
    /// check (`modal_open`) stops it.
    pub fn release(self) {
        if let Some(overlay) = self.shown.try_get_value().flatten() {
            ModalStack::close(&overlay);
        }
    }
}

/// A modal dialog's keydown (the handler on the dialog, see
/// [`modal_while_open`]): Esc runs `on_close` and goes no further, Tab and
/// Shift+Tab go round the dialog's own controls ([`tab_round`]).
pub fn modal_keys(ev: &web_sys::KeyboardEvent, on_close: impl FnOnce()) {
    match ev.key().as_str() {
        "Escape" => {
            ev.stop_propagation();
            on_close();
        }
        "Tab" => {
            if let Some(el) = ev
                .current_target()
                .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
                && let Some(to) = tab_round(&el, ev.shift_key())
            {
                ev.prevent_default();
                let _ = to.focus();
            }
        }
        _ => {}
    }
}

/// What Tab can reach inside a dialog, in order.
const TABBABLE: &str = "a[href], button:not(:disabled), input:not([type=hidden]):not(:disabled), select:not(:disabled), textarea:not(:disabled), iframe, summary, [contenteditable=true], [tabindex]:not([tabindex='-1'])";

/// Where Tab (or Shift+Tab with `back`) goes from the focused element in
/// `dialog` when the browser's own order would leave it: from the last
/// control to the first, from the first back to the last, and from the
/// dialog itself (or anything outside it) to the first or last. `None`
/// when the browser's own step stays inside.
fn tab_round(dialog: &web_sys::Element, back: bool) -> Option<web_sys::HtmlElement> {
    let list = dialog.query_selector_all(TABBABLE).ok()?;
    let items: Vec<web_sys::HtmlElement> = (0..list.length())
        .filter_map(|i| list.item(i))
        .filter_map(|n| n.dyn_into::<web_sys::HtmlElement>().ok())
        .filter(|e| {
            // Tab reaches it (a roving chip's `tabindex="-1"` is skipped:
            // as the last one, Tab from the real last control would leave),
            // shown, and not tucked away in a closed `<details>`.
            let r = e.get_bounding_client_rect();
            e.tab_index() >= 0 && (r.width() > 0.0 || r.height() > 0.0)
        })
        .collect();
    let (first, last) = match (items.first(), items.last()) {
        (Some(f), Some(l)) => (f.clone(), l.clone()),
        _ => return dialog.clone().dyn_into::<web_sys::HtmlElement>().ok(),
    };
    let active = document().active_element();
    let inside = active
        .as_ref()
        .is_some_and(|a| a != dialog && dialog.contains(Some(a)));
    let at = |e: &web_sys::HtmlElement| {
        active
            .as_ref()
            .is_some_and(|a| a == e.unchecked_ref::<web_sys::Element>())
    };
    match (back, inside) {
        (false, false) => Some(first),
        (true, false) => Some(last),
        (false, true) if at(&last) => Some(first),
        (true, true) if at(&first) => Some(last),
        _ => None,
    }
}

thread_local! {
    static OPEN_MODALS: std::cell::RefCell<Vec<web_sys::Element>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The open modals' overlays, last opened on top. Everything beside the
/// top one's path to `<body>` is `inert` (out of Tab, clicks and screen
/// readers); a toast region stays live. A modal opened over another (an
/// update or leave prompt over a library dialog) is on top whatever part
/// of the page it sits in: the page is made inert again for it, and for
/// the one under it when it closes.
struct ModalStack;

/// Whether a modal dialog is open now. A shortcut that would swap the
/// panel holding it (Find, the files panel) does nothing then: the dialog,
/// and what is typed in it, would go with the panel.
pub fn modal_open() -> bool {
    OPEN_MODALS.with(|m| m.borrow().iter().any(|o| o.is_connected()))
}

/// Marks the `inert` a modal set, so only those are taken off.
const INERT_MARK: &str = "data-modal-inert";

impl ModalStack {
    fn open(overlay: &web_sys::Element) {
        OPEN_MODALS.with(|m| m.borrow_mut().push(overlay.clone()));
        Self::apply();
    }

    fn close(overlay: &web_sys::Element) {
        OPEN_MODALS.with(|m| m.borrow_mut().retain(|o| o != overlay));
        Self::apply();
    }

    fn apply() {
        let doc = document();
        if let Ok(marked) = doc.query_selector_all(&format!("[{INERT_MARK}]")) {
            for el in (0..marked.length())
                .filter_map(|i| marked.item(i))
                .filter_map(|n| n.dyn_into::<web_sys::Element>().ok())
            {
                let _ = el.remove_attribute("inert");
                let _ = el.remove_attribute(INERT_MARK);
            }
        }
        let top = OPEN_MODALS.with(|m| m.borrow().iter().rev().find(|o| o.is_connected()).cloned());
        let Some(mut node) = top else {
            return;
        };
        while let Some(parent) = node.parent_element() {
            let mut child = parent.first_element_child();
            while let Some(c) = child {
                let spared = c == node
                    || c.has_attribute("inert")
                    || c.matches(".toast-region, script, style, link")
                        .unwrap_or(false);
                if !spared {
                    let _ = c.set_attribute("inert", "");
                    let _ = c.set_attribute(INERT_MARK, "");
                }
                child = c.next_element_sibling();
            }
            if parent.tag_name().eq_ignore_ascii_case("body") {
                break;
            }
            node = parent;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{is_menu_key, next_index};

    #[test]
    fn a_menu_takes_up_down_home_end_only() {
        for k in ["ArrowUp", "ArrowDown", "Home", "End"] {
            assert!(is_menu_key(k), "{k}");
        }
        for k in [
            "ArrowLeft",
            "ArrowRight",
            "Tab",
            "Enter",
            " ",
            "Escape",
            "a",
        ] {
            assert!(!is_menu_key(k), "{k}");
        }
    }

    /// Each `autofocus` attribute in `src`, as `file:line` (QA-094: a
    /// document applies it once; use [`super::focus_on_mount`]).
    fn autofocus_attrs(file: &str, src: &str) -> Vec<String> {
        let word = concat!("auto", "focus");
        src.lines()
            .enumerate()
            .filter(|(_, l)| !l.trim_start().starts_with("//"))
            .filter(|(_, l)| {
                l.match_indices(word).any(|(at, _)| {
                    let before = l[..at].chars().next_back();
                    let after = l[at + word.len()..].chars().next();
                    let part = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
                    !part(before) && !part(after)
                })
            })
            .map(|(i, _)| format!("{file}:{}", i + 1))
            .collect()
    }

    #[test]
    fn no_field_relies_on_the_autofocus_attribute() {
        fn rust_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    rust_files(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    out.push(path);
                }
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut files = Vec::new();
        for dir in crate::UI_SRC {
            rust_files(&root.join(dir), &mut files);
        }
        assert!(files.len() > 50, "the sources were found");
        let found: Vec<String> = files
            .iter()
            .flat_map(|p| {
                let src = std::fs::read_to_string(p).unwrap();
                autofocus_attrs(&p.strip_prefix(&root).unwrap().display().to_string(), &src)
            })
            .collect();
        assert!(
            found.is_empty(),
            "focus these with `focus_on_mount` (QA-094):\n{}",
            found.join("\n")
        );
    }

    #[test]
    fn an_autofocus_attribute_is_found() {
        let a = concat!("auto", "focus");
        let src = format!(
            "<input\n  {a}\n/>\n<input {a}=true/>\n// {a} in a comment\n<x initial_{a}=1/>"
        );
        assert_eq!(autofocus_attrs("a.rs", &src), ["a.rs:2", "a.rs:4"]);
    }

    #[test]
    fn home_and_end_stay_with_a_text_field() {
        for k in ["", "text", "search", "SEARCH", "number"] {
            assert!(super::text_input_type(k), "{k}");
        }
        for k in ["checkbox", "radio", "button", "range", "color"] {
            assert!(!super::text_input_type(k), "{k}");
        }
    }

    #[test]
    fn arrows_wrap_and_home_end_jump() {
        assert_eq!(next_index("ArrowRight", 2, 3), Some(0));
        assert_eq!(next_index("ArrowLeft", 0, 3), Some(2));
        assert_eq!(next_index("ArrowDown", 0, 3), Some(1));
        assert_eq!(next_index("End", 0, 3), Some(2));
        assert_eq!(next_index("Home", 2, 3), Some(0));
        assert_eq!(next_index("Enter", 0, 3), None);
        assert_eq!(next_index("ArrowRight", 0, 0), None);
    }
}
