//! Pieces the library pages share (Design systems, Plugins, Media,
//! Templates): a modal, an initials tile, uploads, clipboard, file reads.

use super::icons::{Glyph, icon};
use super::tasks::{Tasks, live};
use crate::i18n::{T, t};
use gloo_net::http::Request;
use leptos::prelude::*;
use send_wrapper::SendWrapper;
use serde::de::DeserializeOwned;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;

/// What kind of thing a card is (Prototype, Slide, Video): secondary text
/// with its icon, no fill. A badge is a status (`.badge` in a color) or a
/// tag (`.badge.outline`), never a kind (`tests/badge_roles.rs`).
#[component]
pub fn KindLabel(
    #[prop(optional)] glyph: Option<Glyph>,
    #[prop(into)] text: String,
    #[prop(optional)] testid: Option<&'static str>,
) -> impl IntoView {
    view! { <span class="kind-label" data-testid=testid>{glyph.map(icon)}{text}</span> }
}

/// A modal dialog: Esc and a click on the backdrop close it.
///
/// While it is open the rest of the page is `inert` ([`ModalStack`]) and Tab
/// goes round the dialog's own controls ([`tab_round`]), so focus never
/// leaves it and Esc always reaches it; once it closes, focus goes back to
/// the control that opened it.
///
/// The backdrop is a sibling of the dialog, not its parent, and only the
/// dialog listens for keys: a button inside that closes the modal (or
/// navigates away) removes it while its click is still bubbling, and no
/// listener of the removed tree may run after that.
#[component]
pub fn Modal(
    title: String,
    #[prop(optional, into)] subtitle: MaybeProp<String>,
    glyph: Glyph,
    on_close: Callback<()>,
    #[prop(optional)] wide: bool,
    /// More classes on the dialog (`wide`: 680 px).
    #[prop(optional)]
    class: &'static str,
    /// A destructive question: the icon in the danger color.
    #[prop(optional)]
    danger: bool,
    /// An `alertdialog` (a question that needs an answer) with no ×.
    #[prop(optional)]
    alert: bool,
    #[prop(optional, into)] testid: Option<&'static str>,
    /// A selector inside the dialog to focus on open (the safe answer)
    /// instead of the dialog itself. A text field there opens with its
    /// text picked whole, so typing replaces it (a name to change).
    #[prop(optional, into)]
    initial_focus: Option<&'static str>,
    children: Children,
) -> impl IntoView {
    let label = title.clone();
    // Taken before the dialog takes the focus: the opener gets it back.
    super::focus::return_focus_on_cleanup();
    // Focus the dialog so Esc reaches it right away.
    let dialog = NodeRef::<leptos::html::Div>::new();
    let shown = StoredValue::new(None::<SendWrapper<web_sys::Element>>);
    on_cleanup(move || {
        if let Some(overlay) = shown.try_get_value().flatten() {
            ModalStack::close(&overlay);
        }
    });
    Effect::new(move |_| {
        if let Some(el) = dialog.get() {
            if let Some(overlay) = el.parent_element()
                && shown.with_value(Option::is_none)
            {
                ModalStack::open(&overlay);
                shown.set_value(Some(SendWrapper::new(overlay)));
            }
            let inner = initial_focus
                .and_then(|sel| el.query_selector(sel).ok().flatten())
                .and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok());
            let _ = match inner {
                Some(inner) => inner.focus().inspect(|()| {
                    if let Some(field) = inner.dyn_ref::<web_sys::HtmlInputElement>() {
                        field.select();
                    }
                }),
                None => el.focus(),
            };
        }
    });
    view! {
        <div class="overlay center">
            <div class="modal-backdrop" aria-hidden="true" on:click=move |_| on_close.run(())></div>
            <div
                class=format!("dialog {class}")
                class:lib-wide=wide
                role=if alert { "alertdialog" } else { "dialog" }
                aria-modal="true"
                aria-label=label
                data-testid=testid
                tabindex="-1"
                node_ref=dialog
                on:keydown=move |ev: web_sys::KeyboardEvent| {
                    if ev.key() == "Escape" {
                        ev.stop_propagation();
                        on_close.run(());
                    } else if ev.key() == "Tab"
                        && let Some(el) = ev.current_target().and_then(|t| t.dyn_into::<web_sys::Element>().ok())
                        && let Some(to) = tab_round(&el, ev.shift_key())
                    {
                        ev.prevent_default();
                        let _ = to.focus();
                    }
                }
            >
                <div class="dialog-head">
                    <span class="dialog-icon" class:danger=danger>{icon(glyph)}</span>
                    <div class="grow">
                        <h2>{title}</h2>
                        {move || subtitle.get().map(|s| view! { <p>{s}</p> })}
                    </div>
                    {(!alert).then(|| view! {
                        <button class="icon-btn" aria-label=t(T::Close) data-testid=testid.map(|t| format!("{t}-close"))
                            on:click=move |_| on_close.run(())>
                            {icon(Glyph::Close)}
                        </button>
                    })}
                </div>
                {children()}
            </div>
        </div>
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

/// Whether a key event comes from inside a modal dialog (page shortcuts
/// ignore those).
#[must_use]
pub fn from_dialog(ev: &web_sys::Event) -> bool {
    ev.target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        .and_then(|el| el.closest(".dialog").ok().flatten())
        .is_some()
}

/// Clears `shown` `ms` after it was last set to something, while `tasks`'
/// owner is there: a toast leaves by itself, a newer one waits its full time.
pub fn auto_clear<T: Send + Sync + 'static>(tasks: Tasks, shown: RwSignal<Option<T>>, ms: u32) {
    let seq = StoredValue::new(0u32);
    Effect::new(move |_| {
        if shown.with(Option::is_none) {
            return;
        }
        let n = seq.get_value().wrapping_add(1);
        seq.set_value(n);
        tasks.spawn(async move {
            gloo_timers::future::TimeoutFuture::new(ms).await;
            if seq.try_get_value() == Some(n) {
                shown.set(None);
            }
        });
    });
}

/// A failure as a toast the user can close (`role="alert"`).
#[component]
pub fn ErrorToast(
    #[prop(into)] text: Signal<Option<String>>,
    on_close: Callback<()>,
    testid: &'static str,
) -> impl IntoView {
    view! {
        <div class="toast-region notice" aria-live="assertive">
            {move || text.get().map(|text| view! {
                <div class="toast error" role="alert" data-testid=testid>
                    <span class="toast-ico">{icon(Glyph::Warning)}</span>
                    <span class="toast-text">{text}</span>
                    <button class="chip-x" aria-label=t(T::Close) on:click=move |_| on_close.run(())>{icon(Glyph::Close)}</button>
                </div>
            })}
        </div>
    }
}

/// A page's header: its `<h1>`, the line under it (`.page-sub`, one line
/// long: `tests/page_header.rs`), then `children` (the page's main action).
#[component]
pub fn PageHead(
    title: T,
    #[prop(optional)] sub: Option<T>,
    #[prop(optional)] children: Option<Children>,
) -> impl IntoView {
    view! {
        <header class="page-head">
            <div class="page-title">
                <h1>{t(title)}</h1>
                {sub.map(|s| view! { <p class="page-sub">{t(s)}</p> })}
            </div>
            {children.map(|c| c())}
        </header>
    }
}

/// A library page's search field (`.lib-search`): typing sets `query`.
#[component]
pub fn SearchBox(
    query: RwSignal<String>,
    /// Its placeholder and name.
    label: &'static str,
    testid: &'static str,
    #[prop(optional)] input_ref: Option<NodeRef<leptos::html::Input>>,
) -> impl IntoView {
    view! {
        <label class="lib-search">
            {icon(Glyph::Search)}
            <input class="input small" type="search" data-testid=testid node_ref=input_ref.unwrap_or_default()
                placeholder=label aria-label=label
                prop:value=move || query.get() on:input=live(move |ev| query.set(event_target_value(&ev)))/>
        </label>
    }
}

/// A menu entry: its icon and label (`.menu-item`, `role="menuitem"`).
pub fn menu_item(
    glyph: Glyph,
    label: impl IntoView + 'static,
    testid: impl Into<Option<&'static str>>,
    on_click: impl FnMut(web_sys::MouseEvent) + 'static,
) -> impl IntoView {
    item_of("menu-item", glyph, label, testid.into(), on_click)
}

/// A menu entry that deletes or drops something (`.menu-item.danger`).
pub fn danger_item(
    glyph: Glyph,
    label: impl IntoView + 'static,
    testid: impl Into<Option<&'static str>>,
    on_click: impl FnMut(web_sys::MouseEvent) + 'static,
) -> impl IntoView {
    item_of("menu-item danger", glyph, label, testid.into(), on_click)
}

fn item_of(
    class: &'static str,
    glyph: Glyph,
    label: impl IntoView + 'static,
    testid: Option<&'static str>,
    on_click: impl FnMut(web_sys::MouseEvent) + 'static,
) -> impl IntoView {
    view! {
        <button type="button" class=class role="menuitem" data-testid=testid on:click=on_click>
            {icon(glyph)}{label}
        </button>
    }
}

/// A "…" button and the menu it opens: a [`MenuScrim`] under the menu
/// (a click outside or Esc closes it, the first item takes the focus) and
/// the arrows through its items. `open` is the caller's, so a menu inside
/// a list rebuilt under it stays open (#400).
///
/// [`MenuScrim`]: super::menu_scrim::MenuScrim
#[component]
pub fn MoreMenu(
    open: RwSignal<bool>,
    /// The button's name and tip, and the menu's name.
    label: &'static str,
    /// The button's test id.
    testid: &'static str,
    /// The menu's test id.
    #[prop(optional)]
    list_testid: Option<&'static str>,
    /// More classes on the `.menu-wrap`.
    #[prop(optional)]
    wrap_class: &'static str,
    /// More classes on the `.menu` (`up left`).
    #[prop(optional)]
    menu_class: &'static str,
    /// A small button (`.icon-btn.small`).
    #[prop(optional)]
    small: bool,
    /// The tip on the button's left (`data-tip-pos="left"`).
    #[prop(optional)]
    tip_left: bool,
    /// No tip on the button.
    #[prop(optional)]
    no_tip: bool,
    /// The button's icon, when not "…" (the files panel's "+").
    #[prop(optional)]
    glyph: Option<Glyph>,
    /// The button looks pressed while the menu is open (`.active`).
    #[prop(optional)]
    pressed: bool,
    #[prop(optional)] button_ref: Option<NodeRef<leptos::html::Button>>,
    /// Placed beside the button in window coordinates
    /// ([`anchor_style`](super::files_panel::anchor_style)): a menu in a
    /// box that scrolls or clips. Not in `.preview` (see `menu_class`).
    #[prop(optional)]
    anchored: bool,
    children: ChildrenFn,
) -> impl IntoView {
    let button_ref = button_ref.unwrap_or_default();
    let style = RwSignal::new(String::new());
    let children = StoredValue::new(children);
    view! {
        <div class=format!("menu-wrap {wrap_class}")>
            <button class="icon-btn" class:small=small class:active=move || pressed && open.get() data-testid=testid node_ref=button_ref
                aria-label=label data-tip=(!no_tip).then_some(label) data-tip-pos=tip_left.then_some("left")
                aria-haspopup="menu" aria-expanded=move || open.get().to_string()
                on:click=move |ev| {
                    if anchored {
                        style.set(super::files_panel::anchor_style(&ev, false));
                    }
                    open.update(|o| *o = !*o);
                }>
                {icon(glyph.unwrap_or(Glyph::More))}
            </button>
            <Show when=move || open.get()>
                <super::menu_scrim::MenuScrim on_close=move || open.set(false)/>
                <div class=format!("menu {menu_class}") role="menu" data-testid=list_testid aria-label=label
                    style=move || style.get()
                    on:keydown=move |ev| super::focus::menu_keys(&ev, ".menu-item")>
                    {children.with_value(|c| c())}
                </div>
            </Show>
        </div>
    }
}

/// An inline "are you sure" line (the Projects page pattern; a blocking
/// `window.confirm` would re-enter the app's event handlers).
#[component]
pub fn ConfirmBar(
    message: String,
    on_confirm: Callback<()>,
    on_cancel: Callback<()>,
    #[prop(into)] testid: &'static str,
) -> impl IntoView {
    let label = message.clone();
    view! {
        <div class="card padded confirm-bar" role="alertdialog" aria-label=label data-testid=testid>
            <span class="confirm grow">{message}</span>
            <button class="btn small" on:click=move |_| on_cancel.run(())>{t(T::Cancel)}</button>
            <button class="btn small danger" data-testid=format!("{testid}-yes") on:click=move |_| on_confirm.run(())>{t(T::Delete)}</button>
        </div>
    }
}

/// The select box in the corner of a card in a grid (Media, Projects).
/// A real checkbox, drawn by `.card-check`: hidden until the card is
/// hovered or holds focus, shown once checked and, with `shown` on (one
/// card or more picked), on every card. The label is the 24 px target.
#[component]
pub fn CardCheck(
    /// The box's accessible name.
    label: &'static str,
    #[prop(into)] testid: &'static str,
    #[prop(into)] checked: Signal<bool>,
    /// Picking mode: show the box on every card, not only on hover.
    #[prop(into)]
    shown: Signal<bool>,
    on_toggle: Callback<()>,
) -> impl IntoView {
    view! {
        <label class="card-check" class:shown=move || shown.get()>
            <input type="checkbox" aria-label=label data-testid=testid prop:checked=move || checked.get()
                on:change=live(move |_| on_toggle.run(()))/>
            {icon(Glyph::Check)}
        </label>
    }
}

/// What a form shows when its Save found the file changed since it opened
/// (412 to its `If-Match`): what is typed stays in the form. "Reload"
/// opens the form again on the new copy, dropping what is typed; "Save
/// anyway" writes what is typed over it. Test ids: `{testid}-changed`,
/// `{testid}-reload`, `{testid}-anyway`.
#[component]
pub fn ChangedElsewhere(
    on_reload: Callback<()>,
    on_save_anyway: Callback<()>,
    #[prop(into)] testid: &'static str,
    /// Save anyway is off (a required field is empty).
    #[prop(optional, into)]
    blocked: Signal<bool>,
) -> impl IntoView {
    view! {
        <div class="changed-elsewhere">
            <p class="error-text" role="alert" data-testid=format!("{testid}-changed")>{t(T::ChangedElsewhere)}</p>
            <div class="row wrap">
                <button class="btn small" data-testid=format!("{testid}-reload") on:click=move |_| on_reload.run(())>{t(T::ReloadNewCopy)}</button>
                <button class="btn small" data-testid=format!("{testid}-anyway") disabled=move || blocked.get() on:click=move |_| on_save_anyway.run(())>{t(T::SaveAnyway)}</button>
            </div>
        </div>
    }
}

/// Up to two initials of `name`, for a tile standing in for a logo.
#[must_use]
pub fn initials(name: &str) -> String {
    let words: Vec<&str> = name
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let s: String = match words.as_slice() {
        [] => "?".to_owned(),
        [one] => one.chars().take(2).collect(),
        [a, b, ..] => a.chars().take(1).chain(b.chars().take(1)).collect(),
    };
    s.to_uppercase()
}

/// One of four quiet tints, stable per id (the template covers' tints).
#[must_use]
pub fn tint(id: &str) -> u32 {
    id.bytes()
        .fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b)))
        % 4
}

/// Copies `text` to the clipboard.
pub async fn copy_text(text: &str) -> Result<(), String> {
    let clipboard = web_sys::window()
        .ok_or("no window")?
        .navigator()
        .clipboard();
    JsFuture::from(clipboard.write_text(text))
        .await
        .map(|_| ())
        .map_err(|e| format!("{e:?}"))
}

/// The files picked in an `<input type="file">`.
#[must_use]
pub fn picked_files(ev: &web_sys::Event) -> Vec<web_sys::File> {
    let Some(input) = ev
        .target()
        .and_then(|t| t.dyn_into::<web_sys::HtmlInputElement>().ok())
    else {
        return Vec::new();
    };
    let files = input.files();
    let out = files
        .map(|list| (0..list.length()).filter_map(|i| list.get(i)).collect())
        .unwrap_or_default();
    // Picking the same file again must fire `change` again.
    input.set_value("");
    out
}

/// `POST`s `files` as multipart `file` parts.
pub async fn upload<T: DeserializeOwned>(path: &str, files: &[web_sys::File]) -> Result<T, String> {
    let form = web_sys::FormData::new().map_err(|e| format!("{e:?}"))?;
    for f in files {
        form.append_with_blob_and_filename("file", f, &f.name())
            .map_err(|e| format!("{e:?}"))?;
    }
    let res = Request::post(path)
        .body(form)
        .map_err(|e| e.to_string())?
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !res.ok() {
        // The same words as every other call: no status (QA-081).
        return Err(super::api::error_of(path, res).await.to_string());
    }
    res.json::<T>().await.map_err(|e| e.to_string())
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard base64 with padding.
#[must_use]
pub fn base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for (i, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            if i <= chunk.len() {
                out.push(char::from(B64[((n >> shift) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// A picked file's bytes.
pub async fn file_bytes(file: &web_sys::File) -> Result<Vec<u8>, String> {
    let buf = JsFuture::from(file.array_buffer())
        .await
        .map_err(|e| format!("{e:?}"))?;
    Ok(js_sys::Uint8Array::new(&buf).to_vec())
}

/// A file size as `12 KB` / `3.4 MB`.
#[must_use]
pub fn size_label(bytes: u64) -> String {
    #[allow(clippy::cast_precision_loss)] // display only
    let b = bytes as f64;
    if b < 1024.0 {
        format!("{bytes} B")
    } else if b < 1024.0 * 1024.0 {
        format!("{:.0} KB", b / 1024.0)
    } else {
        format!("{:.1} MB", b / (1024.0 * 1024.0))
    }
}

/// The value of query parameter `key` in the router's address. Not
/// `window.location`: a navigation to another path renders the new page
/// before the browser's address changes, so a page reading that while it
/// mounts got the query of the page it came from (Home's `?skill=` sent
/// the Plugins on to a skill).
#[must_use]
pub fn query_param(key: &str) -> Option<String> {
    leptos_router::hooks::use_query_map()
        .with_untracked(|q| q.get(key))
        .filter(|v| !v.is_empty())
}

/// Text in the UI language from an i18n map (`{ "en": …, "vi": … }`) or a
/// plain string.
#[must_use]
pub fn localized(v: &serde_json::Value) -> Option<String> {
    match v {
        serde_json::Value::String(s) => Some(s.clone()),
        serde_json::Value::Object(m) => m
            .get(crate::i18n::locale().tag())
            .or_else(|| m.get("en"))
            .and_then(|s| s.as_str())
            .map(str::to_owned),
        _ => None,
    }
    .filter(|s| !s.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initials_of_names() {
        assert_eq!(initials("Recipe cards"), "RC");
        assert_eq!(initials("airbnb"), "AI");
        assert_eq!(initials("  "), "?");
    }

    #[test]
    fn base64_matches_the_standard() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64(&[0xff, 0xfe]), "//4=");
    }

    #[test]
    fn sizes_read_well() {
        assert_eq!(size_label(512), "512 B");
        assert_eq!(size_label(4096), "4 KB");
        assert_eq!(size_label(3 * 1024 * 1024 + 400_000), "3.4 MB");
    }
}
