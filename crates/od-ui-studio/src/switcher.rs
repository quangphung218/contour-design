//! Quick switcher (Cmd/Ctrl+P, spec 1.2): fuzzy file search, recently
//! opened files first. Enter opens the highlighted file in a tab.

use super::icons::{Glyph, icon};
use super::studio::StudioCtx;
use super::tasks::live;
use crate::fuzzy;
use crate::i18n::{T, t};
use leptos::prelude::*;

/// Results shown at most.
const MAX_RESULTS: usize = 50;
/// The results list's id: the input's `aria-controls`, and the stem of each
/// option's id for its `aria-activedescendant`.
const SWITCHER_LIST: &str = "switcher-list";

/// The id of option `i` in the list `list`, for `aria-activedescendant`.
pub(super) fn option_id(list: &str, i: usize) -> String {
    format!("{list}-option-{i}")
}

/// The input's `aria-activedescendant`: the option `selected` while the list
/// of `len` holds it. A list that shrank under it (a file gone while the
/// switcher is open) or is empty names none, not an id that is not there.
pub(super) fn active_option(list: &str, selected: usize, len: usize) -> Option<String> {
    (selected < len).then(|| option_id(list, selected))
}

#[component]
pub fn QuickSwitcher(ctx: StudioCtx) -> impl IntoView {
    let query = RwSignal::new(String::new());
    let results = Memo::new(move |_| {
        let paths: Vec<String> = ctx
            .files
            .with(|f| f.iter().map(|f| f.path.clone()).collect());
        let recent = ctx.recent.get();
        query.with(|q| {
            fuzzy::rank(q, &paths, &recent)
                .into_iter()
                .take(MAX_RESULTS)
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
    });
    let close = move || ctx.switcher_open.set(false);
    view! {
        <QuickList
            query=query
            results=results
            class="switcher"
            label=t(T::QuickOpen)
            testid="quick-switcher"
            glyph=Glyph::Search
            input_testid="switcher-input"
            placeholder=t(T::SwitcherPlaceholder)
            list_id=SWITCHER_LIST
            list_label=t(T::SwitcherResults)
            item_testid="switcher-item"
            item=move |path: String| {
                let is_recent = ctx.recent.with(|r| r.contains(&path));
                view! {
                    {icon(super::studio::file_glyph(&path))}
                    <span class="switcher-path mono">{path}</span>
                    {is_recent.then(|| view! { <span class="badge outline">{t(T::RecentBadge)}</span> })}
                }
                .into_any()
            }
            on_pick=move |path: String| {
                ctx.open_file(&path);
                close();
            }
            on_close=close
            empty=move || t(T::SwitcherEmpty).to_owned()
        />
    }
}

/// The search field and list the quick switcher and the command palette
/// share: typing filters `results`, the arrows move through them, Enter
/// or a click picks one, Esc closes. The input is a combobox that names
/// the option it is on (`aria-activedescendant`). A modal dialog: the page
/// behind is inert, Tab stays inside, and focus goes back to the opener
/// (`focus::modal_while_open`, #547).
#[component]
pub fn QuickList<T, I, IV, P, C, E>(
    query: RwSignal<String>,
    #[prop(into)] results: Signal<Vec<T>>,
    /// The overlay's dialog classes (`switcher`, `switcher palette`).
    class: &'static str,
    label: &'static str,
    testid: &'static str,
    glyph: Glyph,
    input_testid: &'static str,
    placeholder: &'static str,
    list_id: &'static str,
    list_label: &'static str,
    item_testid: &'static str,
    /// What an option shows.
    item: I,
    on_pick: P,
    on_close: C,
    /// The line shown when nothing matches.
    empty: E,
    /// Under the list (the palette's key hints).
    #[prop(optional, into)]
    foot: Option<ViewFn>,
) -> impl IntoView
where
    T: Clone + Send + Sync + 'static,
    I: Fn(T) -> IV + Clone + Send + Sync + 'static,
    IV: IntoView + 'static,
    P: Fn(T) + Clone + Send + Sync + 'static,
    C: Fn() + Copy + Send + Sync + 'static,
    E: Fn() -> String + Send + Sync + 'static,
{
    let selected = RwSignal::new(0usize);
    let input = NodeRef::<leptos::html::Input>::new();
    let dialog = NodeRef::<leptos::html::Div>::new();
    let modal = super::focus::modal_while_open(dialog);
    Effect::new(move |_| {
        if let Some(el) = input.get() {
            let _ = el.focus();
        }
    });
    let pick_key = on_pick.clone();
    let on_key = move |ev: web_sys::KeyboardEvent| {
        let n = results.with_untracked(Vec::len);
        match ev.key().as_str() {
            "ArrowDown" => {
                ev.prevent_default();
                selected.update(|s| *s = if n == 0 { 0 } else { (*s + 1) % n });
            }
            "ArrowUp" => {
                ev.prevent_default();
                selected.update(|s| *s = if n == 0 { 0 } else { (*s + n - 1) % n });
            }
            "Enter" => {
                ev.prevent_default();
                let i = selected.get_untracked();
                if let Some(x) = results.with_untracked(|r| r.get(i).cloned()) {
                    // The page is no longer behind a modal when the pick
                    // runs (a palette action that toggles or focuses it).
                    modal.release();
                    pick_key(x);
                }
            }
            // Esc and Tab: one handler on the dialog, none on the input
            // inside it (an Enter that closes the list would drop the
            // dialog's listener while the key still bubbles to it).
            _ => super::focus::modal_keys(&ev, on_close),
        }
    };
    view! {
        <div class="overlay">
            <div class="modal-backdrop" aria-hidden="true" on:click=move |_| on_close()></div>
            <div class=class role="dialog" aria-modal="true" aria-label=label data-testid=testid
                tabindex="-1" node_ref=dialog on:keydown=on_key>
                <div class="switcher-search">
                    {icon(glyph)}
                    <input
                        class="switcher-input"
                        node_ref=input
                        data-testid=input_testid
                        role="combobox"
                        aria-expanded=move || (!results.with(Vec::is_empty)).to_string()
                        aria-autocomplete="list"
                        aria-controls=list_id
                        aria-activedescendant=move || {
                            active_option(list_id, selected.get(), results.with(Vec::len))
                        }
                        placeholder=placeholder
                        prop:value=move || query.get()
                        on:input=live(move |ev| {
                            query.set(event_target_value(&ev));
                            selected.set(0);
                        })
                    />
                    <kbd>"Esc"</kbd>
                </div>
                <ul class="switcher-list" role="listbox" id=list_id hidden=move || results.with(Vec::is_empty) aria-label=list_label>
                    {move || {
                        let list = results.get();
                        if list.is_empty() {
                            // The empty line is beside the list: a listbox holds options only.
                            return ().into_any();
                        }
                        let (item, on_pick) = (item.clone(), on_pick.clone());
                        list.into_iter()
                            .enumerate()
                            .map(|(i, x)| {
                                let on_pick = on_pick.clone();
                                let shown = item(x.clone());
                                view! {
                                    <li
                                        class="switcher-item"
                                        class:selected=move || selected.get() == i
                                        role="option"
                                        id=option_id(list_id, i)
                                        aria-selected=move || (selected.get() == i).to_string()
                                        data-testid=item_testid
                                        on:mousemove=move |_| selected.set(i)
                                        // The pick closes the list: the click
                                        // must not reach its handlers, gone with it.
                                        on:click=move |ev| {
                                            ev.stop_propagation();
                                            modal.release();
                                            on_pick(x.clone());
                                        }
                                    >
                                        {shown}
                                    </li>
                                }
                            })
                            .collect_view()
                            .into_any()
                    }}
                </ul>
                {move || results.with(Vec::is_empty).then(|| view! { <p class="empty small switcher-empty">{empty()}</p> })}
                {foot.map(|f| f.run())}
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_active_option_is_one_the_list_holds() {
        assert_eq!(active_option("l", 0, 3).as_deref(), Some("l-option-0"));
        assert_eq!(active_option("l", 2, 3).as_deref(), Some("l-option-2"));
        assert_eq!(active_option("l", 3, 3), None, "the list shrank under it");
        assert_eq!(active_option("l", 0, 0), None, "no results");
    }
}
