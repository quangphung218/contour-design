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
    let selected = RwSignal::new(0usize);
    let input = NodeRef::<leptos::html::Input>::new();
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
    Effect::new(move |_| {
        if let Some(el) = input.get() {
            let _ = el.focus();
        }
    });
    let close = move || ctx.switcher_open.set(false);
    let pick = move |path: String| {
        ctx.open_file(&path);
        close();
    };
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
                if let Some(p) = results.with_untracked(|r| r.get(i).cloned()) {
                    pick(p);
                }
            }
            "Escape" => {
                ev.prevent_default();
                close();
            }
            _ => {}
        }
    };
    view! {
        <div class="overlay">
            <div class="modal-backdrop" aria-hidden="true" on:click=move |_| close()></div>
            <div
                class="switcher"
                role="dialog"
                aria-label=t(T::QuickOpen)
                data-testid="quick-switcher"
            >
                <div class="switcher-search">
                {icon(Glyph::Search)}
                <input
                    class="switcher-input"
                    node_ref=input
                    data-testid="switcher-input"
                    role="combobox"
                    aria-expanded=move || (!results.with(Vec::is_empty)).to_string()
                    aria-autocomplete="list"
                    aria-controls=SWITCHER_LIST
                    aria-activedescendant=move || {
                        active_option(SWITCHER_LIST, selected.get(), results.with(Vec::len))
                    }
                    placeholder=t(T::SwitcherPlaceholder)
                    prop:value=move || query.get()
                    on:input=live(move |ev| {
                        query.set(event_target_value(&ev));
                        selected.set(0);
                    })
                    on:keydown=on_key
                />
                <kbd>"Esc"</kbd>
                </div>
                <ul class="switcher-list" role="listbox" id=SWITCHER_LIST hidden=move || results.with(Vec::is_empty) aria-label=t(T::SwitcherResults)>
                    {move || {
                        let list = results.get();
                        if list.is_empty() {
                            // The empty line is beside the list: a listbox holds options only.
                            return ().into_any();
                        }
                        let recent = ctx.recent.get();
                        list.into_iter()
                            .enumerate()
                            .map(|(i, path)| {
                                let is_recent = recent.contains(&path);
                                let target = path.clone();
                                view! {
                                    <li
                                        class="switcher-item"
                                        class:selected=move || selected.get() == i
                                        role="option"
                                        id=option_id(SWITCHER_LIST, i)
                                        aria-selected=move || (selected.get() == i).to_string()
                                        data-testid="switcher-item"
                                        on:mousemove=move |_| selected.set(i)
                                        // The pick closes the switcher: the click
                                        // must not reach its handlers, gone with it.
                                        on:click=move |ev| {
                                            ev.stop_propagation();
                                            pick(target.clone());
                                        }
                                    >
                                        {icon(super::studio::file_glyph(&path))}
                                        <span class="switcher-path mono">{path}</span>
                                        {is_recent.then(|| view! { <span class="badge outline">{t(T::RecentBadge)}</span> })}
                                    </li>
                                }
                            })
                            .collect_view()
                            .into_any()
                    }}
                </ul>
                {move || results.with(Vec::is_empty).then(|| view! { <p class="empty small switcher-empty">{t(T::SwitcherEmpty)}</p> })}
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
