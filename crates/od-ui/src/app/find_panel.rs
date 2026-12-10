//! "Find in project" (Cmd/Ctrl+Shift+F, #529): the text of every file of
//! the project, searched on the daemon (`GET …/search`, case and accents
//! folded as the app's other searches), results grouped by file. A result
//! opens its file's source at the line; a page's result can be outlined
//! in the preview (`od:mark`).
//!
//! The panel takes the files panel's place while it is open. It searches
//! again when the query or an option changes, and when the files change
//! (the watcher's refresh), one request at a time, a beat after the last
//! change, and never while the window is hidden (`visible::pause`).
//!
//! Who outlines the preview: Find, from "Show in preview" until another
//! file is shown or the panel closes (then it takes its outline off). The
//! Comments tab and Inspect are closed first (the tab outlines its own
//! comment again on each new page); with Manual edit on, the element is
//! picked in Manual edit instead, which then owns the outline.

use super::icons::{Glyph, icon};
use super::preview_tools::Tool;
use super::studio::StudioCtx;
use super::tasks::{Tasks, live};
use super::{api, bridge, visible};
use crate::i18n::{T, t, tf};
use crate::preview_bridge as pb;
use leptos::prelude::*;
use od_contracts::files::{SearchHit, SearchResponse};
use std::time::Duration;

/// How long typing must stop before a search goes out.
const SETTLE: Duration = Duration::from_millis(200);

/// What Find outlines in the preview: `selector` in `path`, once a frame
/// other than `after` (the one shown when it was asked, another file's or
/// the source view's) shows it. `text` is the match, which the element
/// must hold (#563).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mark {
    pub path: String,
    pub selector: String,
    pub text: String,
    pub after: Option<u32>,
}

/// Find's state, kept in the Studio so a query and its options stay when
/// the panel closes and opens again.
#[derive(Clone, Copy)]
pub struct Find {
    pub open: RwSignal<bool>,
    pub query: RwSignal<String>,
    pub case: RwSignal<bool>,
    pub word: RwSignal<bool>,
    pub regex: RwSignal<bool>,
    /// Asks the open panel to focus its field (a second Cmd+Shift+F).
    pub focus: RwSignal<u32>,
    /// The line the source view shows and marks: (path, line from 1).
    /// Cleared as the panel closes.
    pub line: RwSignal<Option<(String, usize)>>,
    /// Counts the rows opened: the source view scrolls to `line` once for
    /// each, not again as the file is read again (an agent's write).
    pub jump: RwSignal<u32>,
    /// The `jump` the source view last scrolled for.
    pub scrolled: StoredValue<u32>,
    pub mark: RwSignal<Option<Mark>>,
    /// The element focused when the panel opened, to give the focus back.
    opener: StoredValue<Option<web_sys::HtmlElement>, LocalStorage>,
}

impl Find {
    pub fn new() -> Self {
        Self {
            open: RwSignal::new(false),
            query: RwSignal::new(String::new()),
            case: RwSignal::new(false),
            word: RwSignal::new(false),
            regex: RwSignal::new(false),
            focus: RwSignal::new(0),
            line: RwSignal::new(None),
            jump: RwSignal::new(0),
            scrolled: StoredValue::new(0),
            mark: RwSignal::new(None),
            opener: StoredValue::new_local(None),
        }
    }

    /// Opens the panel, or focuses its field when it is open.
    pub fn show(self) {
        if super::lib_ui::modal_open() {
            return;
        }
        if !self.open.get_untracked() {
            let focused = web_sys::window()
                .and_then(|w| w.document())
                .and_then(|d| d.active_element())
                .and_then(|e| wasm_bindgen::JsCast::dyn_into::<web_sys::HtmlElement>(e).ok());
            self.opener.set_value(focused);
            self.open.set(true);
        }
        self.focus.update(|n| *n = n.wrapping_add(1));
    }

    /// Closes the panel and gives the focus back to where it was.
    pub fn hide(self) {
        self.open.set(false);
        self.line.set(None);
        // A palette row that opened it is gone by now: nothing to go back to.
        let opener = self.opener.try_update_value(Option::take).flatten();
        if let Some(el) = opener.filter(|el| el.is_connected()) {
            let _ = el.focus();
        }
    }
}

/// The query string of a search.
pub fn search_query(q: &str, case: bool, word: bool, regex: bool) -> String {
    let mut out = format!("q={}", api::seg(q));
    for (key, on) in [("case", case), ("word", word), ("regex", regex)] {
        if on {
            out.push_str(&format!("&{key}=1"));
        }
    }
    out
}

/// Hits grouped by file, in the order the daemon gave them.
pub fn by_file(hits: &[SearchHit]) -> Vec<(String, Vec<SearchHit>)> {
    let mut out: Vec<(String, Vec<SearchHit>)> = Vec::new();
    for hit in hits {
        match out.last_mut() {
            Some((path, list)) if *path == hit.path => list.push(hit.clone()),
            _ => out.push((hit.path.clone(), vec![hit.clone()])),
        }
    }
    out
}

/// What the result list shows.
#[derive(Debug, Clone, PartialEq)]
enum Shown {
    Nothing,
    Searching,
    Found(SearchResponse),
    Failed(String),
}

impl StudioCtx {
    /// Opens `path`'s source at `line` (a result picked).
    pub(super) fn open_at_line(self, path: &str, line: usize) {
        self.find.line.set(Some((path.to_owned(), line)));
        self.find.jump.update(|n| *n = n.wrapping_add(1));
        self.show_code.set(true);
        self.open_file(path);
    }

    /// Shows `path` rendered and outlines `selector` in it once its frame
    /// is there: Find's own outline, or Manual edit's pick when it is on.
    /// Only an element that holds the match `text` is outlined.
    pub(super) fn show_found(self, path: &str, selector: &str, text: &str) {
        let tool = self.tools.tool.get_untracked();
        if matches!(tool, Some(Tool::Comments | Tool::Inspect)) {
            self.set_tool(None);
        }
        let shown_now =
            self.active_untracked().as_deref() == Some(path) && !self.show_code.get_untracked();
        self.find.mark.set(Some(Mark {
            path: path.to_owned(),
            selector: selector.to_owned(),
            text: text.to_owned(),
            after: (!shown_now).then(|| self.frame_ready.get_untracked()),
        }));
        self.show_code.set(false);
        self.open_file(path);
    }
}

#[component]
pub fn FindPanel(ctx: StudioCtx) -> impl IntoView {
    let find = ctx.find;
    let tasks = Tasks::here();
    let shown = RwSignal::new(Shown::Nothing);
    // A change to search for; `running`: one request at a time.
    let wanted = StoredValue::new(0u64);
    let running = StoredValue::new(false);
    // The files as listed: a refresh that changed nothing searches nothing.
    let files_key = Memo::new(move |_| {
        ctx.files.with(|f| {
            f.iter()
                .map(|f| (f.path.clone(), f.size, f.mtime.to_bits()))
                .collect::<Vec<_>>()
        })
    });
    let run = move || {
        wanted.update_value(|n| *n = n.wrapping_add(1));
        if running.get_value() {
            return;
        }
        running.set_value(true);
        tasks.spawn(async move {
            loop {
                let seen = wanted.get_value();
                // A beat after the last change, and only while shown.
                visible::pause(|on| on.then_some(SETTLE)).await;
                if wanted.get_value() != seen {
                    continue;
                }
                let (q, case, word, regex) = (
                    find.query.get_untracked(),
                    find.case.get_untracked(),
                    find.word.get_untracked(),
                    find.regex.get_untracked(),
                );
                if q.is_empty() {
                    shown.set(Shown::Nothing);
                } else {
                    if !matches!(shown.get_untracked(), Shown::Found(_)) {
                        shown.set(Shown::Searching);
                    }
                    let url = format!(
                        "{}/search?{}",
                        ctx.base(),
                        search_query(&q, case, word, regex)
                    );
                    shown.set(match api::get::<SearchResponse>(&url).await {
                        Ok(found) => Shown::Found(found),
                        Err(e) => Shown::Failed(ctx.failed(&e)),
                    });
                }
                if wanted.get_value() == seen {
                    break;
                }
            }
            running.set_value(false);
        });
    };
    Effect::new(move |_| {
        find.query.track();
        find.case.track();
        find.word.track();
        find.regex.track();
        files_key.with(|_| ());
        run();
    });
    // Find's outline: posted on each new page of its file (an agent's
    // write reloads it), dropped when another file is shown.
    let posted = StoredValue::new(None::<(Mark, u32)>);
    Effect::new(move |_| {
        let rev = ctx.frame_ready.get();
        let active = ctx.active();
        let code = ctx.show_code.get();
        let Some(mark) = find.mark.get() else {
            return;
        };
        if active.as_deref() != Some(mark.path.as_str()) || code {
            if mark.after.is_none() {
                // Shown, then left: the outline went with its page.
                find.mark.set(None);
            }
            return;
        }
        if mark.after == Some(rev) {
            return;
        }
        if ctx.tools.tool.get_untracked() == Some(Tool::Manual) {
            find.mark.set(None);
            ctx.manual_select_found(&mark.selector, &mark.text);
            return;
        }
        let key = (mark.clone(), rev);
        if posted.get_value().as_ref() == Some(&key) {
            return;
        }
        bridge::post_main(&pb::mark_holding(&mark.selector, &mark.text));
        posted.set_value(Some(key));
        if mark.after.is_some() {
            find.mark.set(Some(Mark {
                after: None,
                ..mark
            }));
        }
    });
    on_cleanup(move || {
        if find.mark.try_update(Option::take).flatten().is_some() {
            bridge::post_main(&pb::mark(None, false));
        }
    });
    let input = NodeRef::<leptos::html::Input>::new();
    Effect::new(move |_| {
        find.focus.track();
        if let Some(el) = input.get() {
            let _ = el.focus();
            el.select();
        }
    });
    // Esc closes the panel, and only the panel: the Studio's own Esc
    // (comment mode, a tool) waits behind it.
    let on_keydown = move |ev: web_sys::KeyboardEvent| {
        if ev.key() == "Escape" && !ev.is_composing() {
            ev.prevent_default();
            ev.stop_immediate_propagation();
            find.hide();
        }
    };
    let toggle =
        move |flag: RwSignal<bool>, label: T, glyph: &'static str, testid: &'static str| {
            view! {
                <button
                    type="button"
                    class="find-flag"
                    aria-pressed=move || flag.get().to_string()
                    data-tip=t(label)
                    data-testid=testid
                    on:click=move |_| flag.update(|f| *f = !*f)
                >
                    <span aria-hidden="true">{glyph}</span>
                    <span class="visually-hidden">{t(label)}</span>
                </button>
            }
        };
    // The groups shown, kept as long as a file's hits read the same: a
    // search again after another file changed keeps the rows (and the
    // focus on one) of the files that did not.
    let groups = Memo::new(move |_| match &*shown.read() {
        Shown::Found(found) => by_file(&found.hits),
        _ => Vec::new(),
    });
    let status = move || {
        match shown.get() {
        Shown::Nothing => ().into_any(),
        Shown::Searching => view! { <p class="find-status subtle small" role="status">{t(T::FindSearching)}</p> }.into_any(),
        Shown::Failed(e) => view! { <p class="error-text small" role="alert" data-testid="find-error">{e}</p> }.into_any(),
        Shown::Found(found) if found.hits.is_empty() => {
            view! { <p class="find-status subtle small" role="status" data-testid="find-none">{t(T::FindNone)}</p> }.into_any()
        }
        Shown::Found(found) => {
            let files = groups.with_untracked(Vec::len);
            let summary = tf(T::FindSummary, &[&found.hits.len().to_string(), &files.to_string()]);
            let cut = found.truncated.then(|| {
                view! { <p class="find-status subtle small">{tf(T::FindTruncated, &[&found.hits.len().to_string()])}</p> }
            });
            view! {
                <p class="find-status subtle small" role="status" data-testid="find-summary">{summary}</p>
                {cut}
            }
            .into_any()
        }
    }
    };
    let results = view! {
        <ul class="find-groups" aria-label=t(T::FindResults) data-testid="find-results" hidden=move || groups.with(Vec::is_empty)>
            <For
                each=move || groups.get()
                key=|(path, hits)| {
                    let shape: Vec<(usize, usize, String)> =
                        hits.iter().map(|h| (h.line, h.col, h.preview.clone())).collect();
                    (path.clone(), shape)
                }
                children=move |(path, hits)| view! { <FindGroup ctx=ctx path=path hits=hits/> }
            />
        </ul>
    };
    view! {
        <aside class="files find-panel" aria-label=t(T::FindInProject) data-testid="find-panel" on:keydown=on_keydown>
            <div class="pane-head">
                <span class="pane-title">{t(T::FindInProject)}</span>
                <button class="icon-btn" aria-label=t(T::Close) data-testid="find-close" on:click=move |_| find.hide()>
                    {icon(Glyph::Close)}
                </button>
            </div>
            <div class="find-form">
                <div class="find-field">
                    {icon(Glyph::Search)}
                    <input
                        type="search"
                        class="find-input"
                        node_ref=input
                        data-testid="find-input"
                        aria-label=t(T::FindInProject)
                        placeholder=t(T::FindPlaceholder)
                        prop:value=move || find.query.get()
                        on:input=live(move |ev| find.query.set(event_target_value(&ev)))
                    />
                </div>
                <div class="find-flags" role="group" aria-label=t(T::FindOptions)>
                    {toggle(find.case, T::FindMatchCase, "Aa", "find-case")}
                    {toggle(find.word, T::FindWholeWord, "ab", "find-word")}
                    {toggle(find.regex, T::FindRegex, ".*", "find-regex")}
                </div>
            </div>
            <div class="find-body">{status}{results}</div>
        </aside>
    }
}

/// One file's results: its path and count, then each line.
#[component]
fn FindGroup(ctx: StudioCtx, path: String, hits: Vec<SearchHit>) -> impl IntoView {
    let count = hits.len();
    let glyph = super::studio::file_glyph(&path);
    let shown = path.clone();
    let rows = hits
        .into_iter()
        .map(|hit| view! { <FindRow ctx=ctx hit=hit/> })
        .collect_view();
    view! {
        <li class="find-group" data-testid="find-group" data-path=path.clone()>
            <div class="find-file">
                {icon(glyph)}
                <span class="find-path mono">{shown}</span>
                <span class="badge outline">{count}</span>
            </div>
            <ul class="find-hits">{rows}</ul>
        </li>
    }
}

#[component]
fn FindRow(ctx: StudioCtx, hit: SearchHit) -> impl IntoView {
    let (before, matched, after) = split_preview(&hit.preview, hit.preview_start, hit.len);
    let (path, line) = (hit.path.clone(), hit.line);
    let open = {
        let path = path.clone();
        move |_| ctx.open_at_line(&path, line)
    };
    let show = hit.selector.clone().map(|selector| {
        let path = path.clone();
        let text = matched.clone();
        view! {
            <button
                type="button"
                class="icon-btn find-show"
                aria-label=t(T::FindShowInPreview)
                data-tip=t(T::FindShowInPreview)
                data-tip-pos="left"
                data-testid="find-show"
                on:click=move |_| ctx.show_found(&path, &selector, &text)
            >
                {icon(Glyph::Eye)}
            </button>
        }
    });
    view! {
        <li class="find-hit" data-testid="find-hit">
            <button type="button" class="find-open" data-testid="find-open" data-line=line on:click=open>
                <span class="find-line mono subtle">{line}</span>
                <span class="find-text mono">{before}<mark>{matched}</mark>{after}</span>
            </button>
            {show}
        </li>
    }
}

/// `preview` split around the match of `len` chars starting at char
/// `start`.
fn split_preview(preview: &str, start: usize, len: usize) -> (String, String, String) {
    let chars: Vec<char> = preview.chars().collect();
    let start = start.min(chars.len());
    let end = start.saturating_add(len).min(chars.len());
    (
        chars[..start].iter().collect(),
        chars[start..end].iter().collect(),
        chars[end..].iter().collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(path: &str, line: usize) -> SearchHit {
        SearchHit {
            path: path.into(),
            line,
            col: 1,
            len: 1,
            preview: "x".into(),
            preview_start: 0,
            selector: None,
        }
    }

    #[test]
    fn hits_group_by_file_in_the_order_given() {
        let groups = by_file(&[hit("a.html", 1), hit("a.html", 4), hit("b.css", 2)]);
        let shape: Vec<(String, Vec<usize>)> = groups
            .into_iter()
            .map(|(p, h)| (p, h.into_iter().map(|h| h.line).collect()))
            .collect();
        assert_eq!(
            shape,
            [
                ("a.html".to_owned(), vec![1, 4]),
                ("b.css".to_owned(), vec![2])
            ]
        );
    }

    #[test]
    fn a_preview_splits_around_its_match_in_chars() {
        assert_eq!(
            split_preview("<h1>Ngân hàng</h1>", 4, 9),
            ("<h1>".into(), "Ngân hàng".into(), "</h1>".into())
        );
        assert_eq!(
            split_preview("ab", 5, 3),
            ("ab".into(), String::new(), String::new())
        );
    }
}
