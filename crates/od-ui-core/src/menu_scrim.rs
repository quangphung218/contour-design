//! The click-catcher behind an open drop-down menu. A click on it or Esc
//! closes the menu, as the original's menus do (`FileViewer.tsx`).

use leptos::prelude::*;
use send_wrapper::SendWrapper;
use wasm_bindgen::JsCast;

/// Render it inside the menu's `<Show>`: Esc listens only while it is shown.
#[component]
pub fn MenuScrim(#[prop(into)] on_close: Callback<()>) -> impl IntoView {
    // The menu follows the scrim: its first item takes focus.
    let scrim = NodeRef::<leptos::html::Div>::new();
    // The scrim's parent holds the menu (and often its button).
    open_menu(scrim, on_close, true, false);
    view! { <div class="menu-scrim" node_ref=scrim on:click=move |_| on_close.run(())></div> }
}

/// [`MenuScrim`] with no scrim, for a menu that a press outside closes
/// while the press still reaches what it is on (`composer::close_on_press_outside`):
/// render it inside the menu's `<Show>`, beside the `menu` it names. The
/// menu's first item takes the focus, Esc closes it (while the focus is in
/// the menu's parent, its button there too), and the focus goes back to
/// the button. `checked`: the focus goes to the item that is chosen, if any.
/// Only here: a second one after this would leave the first item the key
/// pressed meanwhile.
#[component]
pub fn MenuFocus(
    menu: NodeRef<leptos::html::Div>,
    #[prop(optional)] checked: bool,
    #[prop(into)] on_close: Callback<()>,
) -> impl IntoView {
    open_menu(menu, on_close, false, checked);
}

/// What [`MenuScrim`] and [`MenuFocus`] share: `node` is in the menu's
/// parent, and is the menu or (`scrim`) right before it.
fn open_menu(node: NodeRef<leptos::html::Div>, on_close: Callback<()>, scrim: bool, checked: bool) {
    close_on_escape(on_close, move || {
        node.get_untracked()
            .and_then(|s| web_sys::Element::from(s).parent_element())
    });
    fn first(menu: Option<web_sys::Element>) -> Option<web_sys::Element> {
        menu?
            .query_selector(super::focus::FIRST_ITEM)
            .ok()
            .flatten()
    }
    if scrim {
        super::focus::focus_while_open(node, |s| first(s.next_element_sibling()));
    } else if checked {
        super::focus::focus_while_open(node, |m| {
            let chosen = m.query_selector("[aria-checked=true]").ok().flatten();
            chosen.or_else(|| first(Some(m.clone())))
        });
    } else {
        super::focus::focus_while_open(node, |m| first(Some(m.clone())));
    }
}

/// While the calling component is mounted, Esc runs `on_close` and nothing
/// else: a capture-phase listener on the window stops the key there, so it
/// does not also leave comment mode, drop a tool or stop a running jury.
/// Only while the layer is on top: the focus is inside `scope` (the menu
/// and its button) or on nothing. A palette, dialog or leave question
/// opened over it takes the focus, and its Esc goes to it.
pub fn close_on_escape(
    on_close: Callback<()>,
    scope: impl Fn() -> Option<web_sys::Element> + 'static,
) {
    capture_escape(move || {
        let ours = on_top(scope());
        if ours {
            on_close.run(());
        }
        ours
    });
}

/// While the calling component is mounted, `run` sees each Esc before the page
/// does, and before the layers that mount later; `true`: it was for it, and
/// nothing else sees that key.
pub fn capture_escape(run: impl Fn() -> bool + 'static) {
    type KeyCallback = wasm_bindgen::closure::Closure<dyn FnMut(web_sys::KeyboardEvent)>;
    let key = KeyCallback::new(move |e: web_sys::KeyboardEvent| {
        if e.key() == "Escape" && !e.is_composing() && run() {
            e.stop_immediate_propagation();
        }
    });
    if let Some(w) = web_sys::window() {
        let _ = w.add_event_listener_with_callback_and_bool(
            "keydown",
            key.as_ref().unchecked_ref(),
            true,
        );
    }
    let key = StoredValue::new(SendWrapper::new(key));
    on_cleanup(move || {
        if let Some(w) = web_sys::window() {
            key.with_value(|k| {
                let _ = w.remove_event_listener_with_callback_and_bool(
                    "keydown",
                    k.as_ref().unchecked_ref(),
                    true,
                );
            });
        }
    });
}

/// Whether a layer whose elements are in `scope` is the top one: the focus
/// is inside it, or on nothing (the page body). A layer above takes it.
fn on_top(scope: Option<web_sys::Element>) -> bool {
    let doc = document();
    let Some(active) = doc.active_element() else {
        return true;
    };
    if doc.body().is_some_and(|b| *b == active) {
        return true;
    }
    // A modal dialog an item opened inside the layer is on top of it.
    scope.is_some_and(|s| s.contains(Some(&active)) && !super::focus::in_modal_inside(&active, &s))
}
