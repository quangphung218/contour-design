//! Frames that live only near the view: project covers, template
//! thumbnails ([`LazyFrame`]) and a deck's slide thumbnails ([`Near`]).
//! A frame loads within [`NEAR`] of its scroll box and goes once it is
//! more than [`FAR`] away; its box stays, the size the card gives it, so
//! nothing moves. Back near, it loads again.
//!
//! A cover runs no script (`sandbox=""`) and cannot be focused or clicked.
//! It loads the page with `still=1`: the daemon leaves its scripts out,
//! which the sandbox would block with a console error each (UI-020), and
//! keeps the page's own URL and no-network CSP. A project's page resolves
//! its relative URLs under the project's preview scope (a `<base href>` the
//! daemon puts in), so its fonts load in the sandboxed frame.

use leptos::prelude::*;
use send_wrapper::SendWrapper;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::Closure;
use web_sys::{Element, IntersectionObserver, IntersectionObserverEntry, IntersectionObserverInit};

type ViewCallback = Closure<dyn FnMut(js_sys::Array, IntersectionObserver)>;

/// Loads this far before the frame enters its scroll box.
const NEAR: &str = "200px";
/// Goes once the frame is this far out of its scroll box: two boxes.
const FAR: &str = "200%";

/// `children` while the box is near its scroll box's view; nothing far
/// from it. The box is `.lazy-frame` (it fills its parent, whatever is
/// in it).
#[component]
pub fn Near(children: ChildrenFn) -> impl IntoView {
    let host = NodeRef::<leptos::html::Span>::new();
    let near = RwSignal::new(false);
    // The observers and their callbacks, kept until the box unmounts.
    let observers =
        StoredValue::new(Vec::<SendWrapper<(IntersectionObserver, ViewCallback)>>::new());
    Effect::new(move |_| {
        let Some(el) = host.get() else {
            return;
        };
        if observers.with_value(|o| !o.is_empty()) {
            return;
        }
        // The margins count from the root only: a frame in a box that
        // scrolls (the thumbnail rail, the page under the sidebar) is cut
        // at that box, so the box is the root.
        let root = scroll_box(&el);
        // Between the two it stays as it is: scrolling to and fro at one
        // place neither loads nor drops it each time. `try_`: a crossing
        // already queued may land once the box is gone.
        let near_one = watch(&el, root.as_ref(), NEAR, move |inside| {
            if inside && near.try_get_untracked() == Some(false) {
                let _ = near.try_set(true);
            }
        });
        let far_one = watch(&el, root.as_ref(), FAR, move |inside| {
            if !inside && near.try_get_untracked() == Some(true) {
                let _ = near.try_set(false);
            }
        });
        match (near_one, far_one) {
            (Some(a), Some(b)) => observers.set_value(vec![a, b]),
            // No IntersectionObserver (or only one of the two): load right
            // away, for good, rather than load and never drop or never load.
            (a, b) => {
                for o in a.iter().chain(b.iter()) {
                    o.0.disconnect();
                }
                near.set(true);
            }
        }
    });
    on_cleanup(move || {
        observers.with_value(|o| {
            for o in o {
                o.0.disconnect();
            }
        });
    });
    view! {
        <span class="lazy-frame" node_ref=host>
            {move || near.get().then(|| children())}
        </span>
    }
}

/// Observes `el` against `root` (the viewport when `None`) grown by
/// `margin`; `on` gets whether it is inside, on each crossing.
fn watch(
    el: &Element,
    root: Option<&Element>,
    margin: &str,
    on: impl Fn(bool) + 'static,
) -> Option<SendWrapper<(IntersectionObserver, ViewCallback)>> {
    let callback = ViewCallback::new(move |entries: js_sys::Array, _| {
        // The last entry is the latest crossing.
        let inside = entries
            .iter()
            .filter_map(|e| e.dyn_into::<IntersectionObserverEntry>().ok())
            .next_back()
            .map(|e| e.is_intersecting());
        if let Some(inside) = inside {
            on(inside);
        }
    });
    let init = IntersectionObserverInit::new();
    init.set_root_margin(margin);
    init.set_root(root);
    let obs =
        IntersectionObserver::new_with_options(callback.as_ref().unchecked_ref(), &init).ok()?;
    obs.observe(el);
    Some(SendWrapper::new((obs, callback)))
}

/// The nearest box above `el` that scrolls, below `<body>`; `None` for the
/// page itself.
fn scroll_box(el: &Element) -> Option<Element> {
    let window = web_sys::window()?;
    let mut at = el.parent_element();
    while let Some(e) = at {
        if matches!(e.tag_name().as_str(), "BODY" | "HTML") {
            return None;
        }
        if let Ok(Some(style)) = window.get_computed_style(&e) {
            let on = |axis: &str| style.get_property_value(axis).is_ok_and(|v| scrolls(&v));
            if on("overflow-y") || on("overflow-x") {
                return Some(e);
            }
        }
        at = e.parent_element();
    }
    None
}

/// Whether an `overflow` value lets the box scroll.
fn scrolls(overflow: &str) -> bool {
    matches!(overflow.trim(), "auto" | "scroll")
}

/// A scaled-down still copy of `src`, live only near the view. `loaded`
/// turns true once the page has loaded.
#[component]
pub fn LazyFrame(src: String, #[prop(optional)] loaded: Option<RwSignal<bool>>) -> impl IntoView {
    let src = still_url(&src);
    view! {
        <Near>
            <iframe
                class="cover-frame"
                sandbox=""
                src=src.clone()
                tabindex="-1"
                title=""
                on:load=move |_| if let Some(l) = loaded {
                    let _ = l.try_set(true);
                }
            ></iframe>
        </Near>
    }
}

/// `src` asking for the page without its scripts.
#[must_use]
pub fn still_url(src: &str) -> String {
    let (path, hash) = match src.split_once('#') {
        Some((path, hash)) => (path, format!("#{hash}")),
        None => (src, String::new()),
    };
    let sep = if path.contains('?') { '&' } else { '?' };
    format!("{path}{sep}still=1{hash}")
}

#[cfg(test)]
mod tests {
    use super::{scrolls, still_url};

    #[test]
    fn only_a_box_that_scrolls_is_a_root() {
        assert!(scrolls("auto") && scrolls("scroll") && scrolls(" auto "));
        // `hidden` and `clip` cut the frame but never scroll it into view:
        // a cover's own box is `overflow: hidden`.
        for v in ["visible", "hidden", "clip", ""] {
            assert!(!scrolls(v), "{v}");
        }
    }

    #[test]
    fn still_is_added_to_the_query() {
        assert_eq!(
            still_url("/api/projects/p/raw/index.html"),
            "/api/projects/p/raw/index.html?still=1"
        );
        assert_eq!(
            still_url("/api/design-templates/a/example?v=2#top"),
            "/api/design-templates/a/example?v=2&still=1#top"
        );
    }
}
