//! Version compare (#526): two versions of a page side by side (scrolling
//! and slides linked), one over the other (a split or an opacity), or as
//! a line diff of their source. Restore either one from here, as from the
//! list.

use super::api;
use super::bridge;
use super::icons::{Glyph, icon};
use super::lib_ui::Modal;
use super::studio::StudioCtx;
use super::tasks::{Tasks, live};
use super::versions::{restore_version, versions_url};
use crate::i18n::{T, t, tf};
use crate::preview_bridge::{BridgeMsg, Slide};
use leptos::prelude::*;
use od_contracts::{
    DiffRow, DiffRowKind, FileVersion, VersionContentResponse, VersionDiffResponse,
};

/// Two versions of one page to compare: A the older, B the newer.
#[derive(Debug, Clone, PartialEq)]
pub struct Comparing {
    /// The page they are versions of: open only while it is shown.
    pub path: String,
    pub a: FileVersion,
    pub b: FileVersion,
}

/// The pair the Versions list's picks make, older first: two picked, or
/// one with the current version. `None` for none, one that is the current
/// one, or one when no version is current (the page on disk is none of
/// them: an agent writing it).
#[must_use]
pub fn compare_pair(picked: &[String], list: &[FileVersion]) -> Option<(FileVersion, FileVersion)> {
    let find = |id: &String| list.iter().find(|v| &v.id == id).cloned();
    let (x, y) = match picked {
        [one] => (find(one)?, list.iter().find(|v| v.current).cloned()?),
        [one, two] => (find(one)?, find(two)?),
        _ => return None,
    };
    if x.id == y.id {
        return None;
    }
    Some(if x.version <= y.version {
        (x, y)
    } else {
        (y, x)
    })
}

/// Picks or unpicks `id`; a third pick drops the first one picked.
pub fn toggle_pick(picked: &mut Vec<String>, id: &str) {
    if let Some(i) = picked.iter().position(|p| p == id) {
        picked.remove(i);
        return;
    }
    picked.push(id.to_owned());
    if picked.len() > 2 {
        picked.remove(0);
    }
}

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    Side,
    Overlay,
    Source,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Over {
    Split,
    Fade,
}

/// A side's page, as loaded for its frame.
type Page = Option<Result<VersionContentResponse, String>>;

fn frame_of(node: NodeRef<leptos::html::Iframe>) -> Option<web_sys::HtmlIFrameElement> {
    node.get_untracked().map(|f| {
        let el: &web_sys::HtmlIFrameElement = &f;
        el.clone()
    })
}

#[component]
pub fn CompareView(ctx: StudioCtx, c: Comparing) -> impl IntoView {
    let close = Callback::new(move |()| ctx.comparing.set(None));
    // Another page shown (a tab, a shortcut, a rename): these are not its
    // versions.
    let path = c.path.clone();
    Effect::new(move |_| {
        if ctx.active().as_deref() != Some(path.as_str()) {
            ctx.comparing.set(None);
        }
    });
    let tasks = Tasks::here();
    let view = RwSignal::new(View::Side);
    let over = RwSignal::new(Over::Split);
    let amount = RwSignal::new(50u32);
    let pages: [RwSignal<Page>; 2] = [RwSignal::new(None), RwSignal::new(None)];
    let diff = RwSignal::new(None::<Result<VersionDiffResponse, String>>);
    let url = versions_url(ctx, &c.path);
    for (side, v) in [&c.a, &c.b].into_iter().enumerate() {
        let page = pages[side];
        let u = format!("{url}/{}?compare=1", api::seg(&v.id));
        tasks.spawn(async move {
            let res = api::get::<VersionContentResponse>(&u)
                .await
                .map_err(|e| ctx.failed(&e));
            page.try_set(Some(res));
        });
    }
    {
        let u = format!("{url}/diff?a={}&b={}", api::seg(&c.a.id), api::seg(&c.b.id));
        tasks.spawn(async move {
            let res = api::get::<VersionDiffResponse>(&u)
                .await
                .map_err(|e| ctx.failed(&e));
            diff.try_set(Some(res));
        });
    }
    let changed = Memo::new(move |_| {
        diff.with(|d| {
            d.as_ref()
                .and_then(|d| d.as_ref().ok())
                .and_then(|d| d.changed_slides.clone())
        })
    });

    // The frames and what each says of its deck.
    let frames = [NodeRef::<leptos::html::Iframe>::new(), NodeRef::new()];
    let counts = [RwSignal::new(None::<u32>), RwSignal::new(None::<u32>)];
    let slide = RwSignal::new(0u32);
    let deck = move || counts[0].get().or(counts[1].get()).is_some();
    let total = move || {
        counts[0]
            .get()
            .unwrap_or(0)
            .max(counts[1].get().unwrap_or(0))
    };
    let post = move |side: usize, msg: &serde_json::Value| {
        if let Some(f) = frame_of(frames[side]) {
            bridge::post(&f, msg);
        }
    };
    let go = move |i: u32| {
        slide.set(i);
        for side in 0..2 {
            post(side, &Slide::Go(i).message());
        }
    };
    let jump = move |forward: bool| {
        let to = changed.with_untracked(|c| {
            c.as_deref()
                .and_then(|c| next_change(c, slide.get_untracked(), forward))
        });
        if let Some(i) = to {
            go(i);
        }
    };
    let messages = window_event_listener(leptos::ev::message, move |ev| {
        let Some((side, msg)) = (0..2).find_map(|side| {
            let frame = frame_of(frames[side])?;
            bridge::decode_from(&ev, &[frame]).map(|(_, msg)| (side, msg))
        }) else {
            return;
        };
        let other = 1 - side;
        match msg {
            BridgeMsg::Scroll { x, y } => {
                post(
                    other,
                    &serde_json::json!({ "type": "od:scroll-to", "x": x, "y": y }),
                );
            }
            BridgeMsg::DeckReady { count } => {
                counts[side].set(Some(count));
                post(side, &Slide::Go(slide.get_untracked()).message());
            }
            BridgeMsg::SlideState { active, count } => {
                counts[side].set(Some(count));
                // The user moved this frame's deck itself: the other follows.
                if !in_step(active, count, slide.get_untracked()) {
                    slide.set(active);
                    post(other, &Slide::Go(active).message());
                }
            }
            BridgeMsg::Esc => close.run(()),
            BridgeMsg::CompareKey { key } => jump(key == "]"),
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
        jump(key == "]");
    });
    on_cleanup(move || {
        messages.remove();
        keys.remove();
    });

    let (a, b) = (c.a.clone(), c.b.clone());
    let title = tf(
        T::CompareVersions,
        &[&a.version.to_string(), &b.version.to_string()],
    );
    let frame = move |side: usize, v: FileVersion| {
        let page = pages[side];
        let style = move || match (side, view.get(), over.get()) {
            (1, View::Overlay, Over::Split) => format!("clip-path: inset(0 0 0 {}%)", amount.get()),
            (1, View::Overlay, Over::Fade) => {
                format!("opacity: {}", f64::from(amount.get()) / 100.0)
            }
            _ => String::new(),
        };
        view! {
            {move || page.with(|p| match p {
                None => view! { <p class="empty small compare-wait">{t(T::Loading)}</p> }.into_any(),
                Some(Err(e)) => view! { <p class="error-text small" role="alert">{e.clone()}</p> }.into_any(),
                Some(Ok(r)) => view! {
                    <iframe
                        class="compare-frame"
                        data-testid=if side == 0 { "compare-frame-a" } else { "compare-frame-b" }
                        title=tf(T::VersionLabel, &[&v.version.to_string()])
                        sandbox="allow-scripts"
                        srcdoc=r.content.clone()
                        style=style
                        node_ref=frames[side]
                    ></iframe>
                }.into_any(),
            })}
        }
    };
    let unlinked = move || {
        pages
            .iter()
            .any(|p| p.with(|p| matches!(p, Some(Ok(r)) if !r.bridged)))
    };
    let head = move |side: usize, v: FileVersion| {
        let id = v.id.clone();
        let path = c.path.clone();
        view! {
            <div class="compare-side-head">
                <span class="badge outline">{if side == 0 { "A" } else { "B" }}</span>
                <strong>{tf(T::VersionLabel, &[&v.version.to_string()])}</strong>
                {v.current.then(|| view! { <span class="badge accent">{t(T::Current)}</span> })}
                <span class="spacer"></span>
                <button
                    class="btn small"
                    data-testid=if side == 0 { "compare-restore-a" } else { "compare-restore-b" }
                    disabled=v.current
                    on:click=move |_| {
                        restore_version(ctx, path.clone(), id.clone());
                        close.run(());
                    }
                >
                    {icon(Glyph::Restore)}{tf(T::RestoreOf, &[&v.version.to_string()])}
                </button>
            </div>
        }
    };
    let tab = move |v: View, label: &'static str, testid: &'static str| {
        view! {
            <button
                class="seg"
                role="radio"
                data-testid=testid
                aria-checked=move || (view.get() == v).to_string()
                tabindex=move || super::focus::roving(view.get() == v)
                class:active=move || view.get() == v
                on:click=move |_| view.set(v)
            >
                {label}
            </button>
        }
    };
    let mode = move |m: Over, label: &'static str, testid: &'static str| {
        view! {
            <button
                class="seg"
                role="radio"
                data-testid=testid
                aria-checked=move || (over.get() == m).to_string()
                tabindex=move || super::focus::roving(over.get() == m)
                class:active=move || over.get() == m
                on:click=move |_| over.set(m)
            >
                {label}
            </button>
        }
    };
    view! {
        <Modal title=title glyph=Glyph::History class="compare" testid="compare" on_close=close>
            <div class="compare-bar">
                <div class="segmented small" role="radiogroup" aria-label=t(T::CompareAs)
                    on:keydown=move |ev| super::focus::group_keys(&ev, true)>
                    {tab(View::Side, t(T::SideBySide), "compare-tab-side")}
                    {tab(View::Overlay, t(T::Overlay), "compare-tab-overlay")}
                    {tab(View::Source, t(T::SourceDiff), "compare-tab-source")}
                </div>
                <Show when=move || view.get() == View::Overlay>
                    <div class="segmented small" role="radiogroup" aria-label=t(T::OverlayMode)
                        on:keydown=move |ev| super::focus::group_keys(&ev, true)>
                        {mode(Over::Split, t(T::CompareSplit), "compare-split")}
                        {mode(Over::Fade, t(T::CompareFade), "compare-fade")}
                    </div>
                    <label class="compare-amount small">
                        {move || if over.get() == Over::Split { t(T::SplitAt) } else { t(T::OpacityOfB) }}
                        <input
                            type="range"
                            min="0"
                            max="100"
                            data-testid="compare-amount"
                            prop:value=move || amount.get().to_string()
                            on:input=live(move |ev| amount.set(event_target_value(&ev).parse().unwrap_or(50)))
                        />
                    </label>
                </Show>
                <span class="spacer"></span>
                <Show when=move || deck() && view.get() != View::Source>
                    <div class="row compare-slides">
                        <button class="icon-btn" aria-label=t(T::PrevSlide) data-tip=t(T::PrevSlide)
                            data-testid="compare-prev" disabled=move || slide.get() == 0
                            on:click=move |_| go(slide.get_untracked().saturating_sub(1))>
                            {icon(Glyph::ChevronLeft)}
                        </button>
                        <span class="small mono" data-testid="compare-slide">
                            {move || tf(T::SlideOf, &[&(slide.get() + 1).to_string(), &total().to_string()])}
                        </span>
                        <button class="icon-btn" aria-label=t(T::NextSlide) data-tip=t(T::NextSlide)
                            data-testid="compare-next" disabled=move || { slide.get() + 1 >= total() }
                            on:click=move |_| go(slide.get_untracked() + 1)>
                            {icon(Glyph::ChevronRight)}
                        </button>
                        <button class="btn small ghost" data-testid="compare-prev-change"
                            disabled=move || changed.with(|c| c.as_deref().and_then(|c| next_change(c, slide.get(), false)).is_none())
                            on:click=move |_| jump(false)>
                            {t(T::PrevChange)}<kbd>"["</kbd>
                        </button>
                        <button class="btn small ghost" data-testid="compare-next-change"
                            disabled=move || changed.with(|c| c.as_deref().and_then(|c| next_change(c, slide.get(), true)).is_none())
                            on:click=move |_| jump(true)>
                            {t(T::NextChange)}<kbd>"]"</kbd>
                        </button>
                    </div>
                </Show>
            </div>
            <Show when=move || unlinked() && view.get() != View::Source>
                <p class="subtle small compare-note">{t(T::CompareUnlinked)}</p>
            </Show>
            <div
                class="compare-stage"
                class:overlaid=move || view.get() == View::Overlay
                style=move || if view.get() == View::Source { "display:none" } else { "" }
            >
                <div class="compare-side">
                    {head(0, a.clone())}
                    <div class="compare-box">{frame(0, a.clone())}</div>
                </div>
                <div class="compare-side">
                    {head(1, b.clone())}
                    <div class="compare-box">{frame(1, b.clone())}</div>
                </div>
            </div>
            <Show when=move || view.get() == View::Source>
                <SourceDiff diff=diff/>
            </Show>
        </Modal>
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

#[component]
fn SourceDiff(diff: RwSignal<Option<Result<VersionDiffResponse, String>>>) -> impl IntoView {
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
    use od_contracts::{FileKind, VersionSource};

    fn v(id: &str, n: u32, current: bool) -> FileVersion {
        FileVersion {
            id: id.to_owned(),
            file_name: "a.html".to_owned(),
            version: n,
            label: String::new(),
            created_at: 0,
            source: VersionSource::Ai,
            prompt: None,
            prompt_source: None,
            restore_from_version_id: None,
            size: 0,
            mime: "text/html".to_owned(),
            kind: FileKind::Html,
            current,
            content_digest: None,
            parent_version_id: None,
        }
    }

    fn ids(p: Option<(FileVersion, FileVersion)>) -> Option<(String, String)> {
        p.map(|(a, b)| (a.id, b.id))
    }

    #[test]
    fn two_picks_compare_older_with_newer() {
        let list = [v("c", 3, true), v("b", 2, false), v("a", 1, false)];
        let pair = |p: &[&str]| {
            let p: Vec<String> = p.iter().map(|s| (*s).to_owned()).collect();
            ids(compare_pair(&p, &list))
        };
        let want = Some(("a".to_owned(), "c".to_owned()));
        assert_eq!(pair(&["c", "a"]), want);
        assert_eq!(pair(&["a", "c"]), want);
        // One: with the current one.
        assert_eq!(pair(&["b"]), Some(("b".to_owned(), "c".to_owned())));
        // The current one alone, none, an id no longer listed: nothing.
        assert_eq!(pair(&["c"]), None);
        assert_eq!(pair(&[]), None);
        assert_eq!(pair(&["gone"]), None);
        assert_eq!(pair(&["gone", "a"]), None);
    }

    #[test]
    fn one_pick_with_no_current_version_compares_nothing() {
        let list = [v("b", 2, false), v("a", 1, false)];
        assert_eq!(ids(compare_pair(&["a".to_owned()], &list)), None);
        assert_eq!(
            ids(compare_pair(&["a".to_owned(), "b".to_owned()], &list)),
            Some(("a".to_owned(), "b".to_owned()))
        );
    }

    #[test]
    fn a_third_pick_drops_the_first() {
        let mut picked = Vec::new();
        toggle_pick(&mut picked, "a");
        toggle_pick(&mut picked, "b");
        toggle_pick(&mut picked, "c");
        assert_eq!(picked, ["b", "c"]);
        toggle_pick(&mut picked, "b");
        assert_eq!(picked, ["c"]);
    }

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
}
