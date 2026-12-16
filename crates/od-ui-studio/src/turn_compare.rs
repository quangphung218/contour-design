//! Compare a turn (#599): the page before (A) and after (B) one agent
//! turn, side by side, and keep one. Read from the turn's checkpoint
//! (`GET /api/runs/{id}/checkpoint/file`), so opening it writes nothing.
//! Each frame loads its page from `frameUrl` (#602), with the files the
//! page loads as that side has them. Tabs, frames, overlay, linked
//! scrolling and the Source tab (`…/checkpoint/diff`) are Version
//! compare's (`compare_frames`).
//!
//! Keeping the side the project stands on writes nothing either; keeping
//! the other one is the turn's own Undo (A) or Redo (B), with every rule
//! of #525: a file changed since is never written over, and is named
//! before the write.

use super::api;
use super::compare_frames::{
    CompareFrame, Fit, LineDiff, Linked, ModeBar, Modes, SlideNav, SourceDiff, View,
};
use super::icons::Glyph;
use super::lib_ui::Modal;
use super::studio::StudioCtx;
use super::tasks::{Tasks, live};
use super::undo_turn::{Way, reason_text, refusal};
use crate::i18n::{T, t};
use leptos::prelude::*;
use od_contracts::{
    ChangeKind, CheckpointChange, CheckpointState, SideStatus, SkippedFile, TurnCheckpoint,
    TurnDiffResponse, TurnSideFile,
};

/// The pages a turn changed: its HTML files with bytes kept.
#[must_use]
pub fn changed_pages(changes: &[CheckpointChange]) -> Vec<String> {
    changes
        .iter()
        .filter(|c| !c.too_large && is_page(&c.path))
        .map(|c| c.path.clone())
        .collect()
}

fn is_page(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".html") || lower.ends_with(".htm")
}

fn is_image(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    [".png", ".jpg", ".jpeg", ".gif", ".webp", ".svg"]
        .iter()
        .any(|e| lower.ends_with(e))
}

/// The page Compare opens on (#599 c2): the one shown in the preview when
/// the turn changed it, else the first page it changed. A turn that
/// changed no page but what pages load (a stylesheet, an image) opens on
/// the page shown (#602), each side with the files as that side has them;
/// none when no page is shown.
#[must_use]
pub fn default_page(changes: &[CheckpointChange], shown: Option<&str>) -> Option<String> {
    if !changes.iter().any(|c| is_page(&c.path)) {
        return shown.filter(|s| is_page(s)).map(str::to_owned);
    }
    let pages = changed_pages(changes);
    // The name as shown first: a turn that renamed a page in case only
    // (`A.html` → `a.html`) changed both names.
    shown
        .and_then(|s| {
            let key = od_contracts::name_key(s);
            pages
                .iter()
                .find(|p| p.as_str() == s)
                .or_else(|| pages.iter().find(|p| od_contracts::name_key(p) == key))
                .cloned()
        })
        .or_else(|| pages.into_iter().next())
}

/// Which side a project stands on: B once the turn is done, A once undone.
/// `None` while it goes either way (or has no checkpoint): nothing to keep.
#[must_use]
pub fn standing(state: CheckpointState) -> Option<usize> {
    match state {
        CheckpointState::Done => Some(1),
        CheckpointState::Undone => Some(0),
        _ => None,
    }
}

/// What a refused keep says: the turn's Undo (A) or Redo (B) refused, in
/// the words of the Undo dialog's own (#596: a redo says redo).
fn keep_refusal(side: usize, e: &api::HttpError) -> String {
    refusal(if side == 0 { Way::Undo } else { Way::Redo }, e)
}

type Side = Option<Result<TurnSideFile, String>>;

/// Whether keeping side `i` is off for want of its bytes (#599): the
/// side the project is not on, with a file whose bytes on it are not there
/// (`missing_blob`), so the undo or redo would leave that file.
#[must_use]
pub fn keep_lacks_bytes(marked: &TurnCheckpoint, i: usize) -> bool {
    standing(marked.state).is_some_and(|s| s != i) && marked.changes.iter().any(|c| c.missing_blob)
}

/// The Compare dialog of `run`'s turn. `checkpoint` is the turn row's:
/// a keep that writes sets it, so the row turns to Undo or Redo. `row` is
/// the row's tasks: a keep closed before its answer still sets the row.
#[component]
pub fn TurnCompare(
    run: String,
    checkpoint: RwSignal<Option<TurnCheckpoint>>,
    row: Tasks,
    on_close: Callback<()>,
) -> impl IntoView {
    let ctx = expect_context::<StudioCtx>();
    let tasks = Tasks::here();
    let run = StoredValue::new(run);
    // The checkpoint with `changed_since`, read once when it opens.
    let marked = RwSignal::new(None::<TurnCheckpoint>);
    let page = RwSignal::new(None::<String>);
    let sides: [RwSignal<Side>; 2] = [RwSignal::new(None), RwSignal::new(None)];
    // The page's line diff (the Source tab, and the slides `[` `]` visit).
    let diff = RwSignal::new(None::<Result<LineDiff, String>>);
    let modes = Modes::new();
    // Frames, bar, linked scrolling and slides, overlay: Version
    // compare's (#526), at the Studio's device width.
    let linked = Linked::new(diff, on_close);
    let fit = Fit::new(ctx);
    let shown = RwSignal::new(1usize);
    let confirming = RwSignal::new(None::<usize>);
    // The Keep buttons: Cancel of the question gives focus back to its own,
    // never to the page under the dialog.
    let keeps = [NodeRef::<leptos::html::Button>::new(), NodeRef::new()];
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    // The files a keep that wrote left: the dialog stays open on them.
    let left = RwSignal::new(Vec::<SkippedFile>::new());
    // Focus goes to that list once it shows: the Keep pressed was off
    // while it ran, so focus left the dialog (Esc then closes nothing).
    let left_box = NodeRef::<leptos::html::Div>::new();
    Effect::new(move |_| {
        if !left.with(Vec::is_empty)
            && let Some(b) = left_box.get()
        {
            let _ = b.focus();
        }
    });
    // Reads the marks again; `first` also picks the page to open on.
    let read_marks = move |first: bool| {
        let path = format!(
            "/api/runs/{}/checkpoint?changed=1",
            api::seg(&run.get_value())
        );
        let active = ctx.active();
        tasks.spawn(async move {
            match api::get::<Option<TurnCheckpoint>>(&path).await {
                Ok(Some(c)) => {
                    if first {
                        page.try_set(default_page(&c.changes, active.as_deref()));
                    }
                    marked.try_set(Some(c));
                }
                Ok(None) if first => on_close.run(()),
                Ok(None) => {}
                Err(e) => {
                    error.try_set(Some(ctx.failed(&e)));
                }
            }
        });
    };
    read_marks(true);
    {
        Effect::new(move |_| {
            let Some(p) = page.get() else { return };
            linked.reset();
            diff.set(None);
            {
                let u = format!(
                    "/api/runs/{}/checkpoint/diff?path={}",
                    api::seg(&run.get_value()),
                    api::seg(&p)
                );
                let asked = p.clone();
                tasks.spawn(async move {
                    let res = api::get::<TurnDiffResponse>(&u)
                        .await
                        .map(LineDiff::from)
                        .map_err(|e| ctx.failed(&e));
                    if page.get_untracked().as_deref() == Some(asked.as_str()) {
                        diff.try_set(Some(res));
                    }
                });
            }
            for (i, side) in ["before", "after"].into_iter().enumerate() {
                sides[i].set(None);
                let u = format!(
                    "/api/runs/{}/checkpoint/file?path={}&side={side}&compare=1",
                    api::seg(&run.get_value()),
                    api::seg(&p)
                );
                let asked = p.clone();
                tasks.spawn(async move {
                    let res = api::get::<TurnSideFile>(&u)
                        .await
                        .map_err(|e| ctx.failed(&e));
                    // Another page picked meanwhile: its own answer shows.
                    if page.get_untracked().as_deref() == Some(asked.as_str()) {
                        sides[i].try_set(Some(res));
                    }
                });
            }
        });
    }

    let changed_since = move || {
        marked.with(|m| {
            m.iter()
                .flat_map(|m| m.changes.iter())
                .filter(|c| c.changed_since)
                .map(|c| c.path.clone())
                .collect::<Vec<_>>()
        })
    };
    let state = move || checkpoint.with(|c| c.as_ref().map(|c| c.state));
    // The page shown has no bytes on that side, or another file the keep
    // would put back has none (the keep would leave it).
    let unavailable = move |i: usize| {
        sides[i].with(|s| matches!(s, Some(Ok(f)) if f.status == SideStatus::Unavailable))
            || marked.with(|m| m.as_ref().is_some_and(|m| keep_lacks_bytes(m, i)))
    };
    let write = move |i: usize| {
        let way = if i == 0 { "undo" } else { "redo" };
        let path = format!("/api/runs/{}/{way}", api::seg(&run.get_value()));
        // The Keep pressed (or the question's) goes off while it runs, and a
        // focused button turned off drops focus to the page: Esc, caught on
        // the dialog, would then close nothing. Focus stays in the dialog.
        if let Some(d) = keeps[i]
            .get_untracked()
            .and_then(|b| b.closest("[role=dialog]").ok().flatten())
            .and_then(|d| wasm_bindgen::JsCast::dyn_into::<web_sys::HtmlElement>(d).ok())
        {
            let _ = d.focus();
        }
        busy.set(true);
        error.set(None);
        left.set(Vec::new());
        let work = async move { api::post::<_, TurnCheckpoint>(&path, &()).await };
        // The row's tasks: the dialog closed meanwhile, the row still
        // turns to Undo or Redo and the files are read again.
        row.spawn_then(work, move |res| {
            if let Ok(c) = &res {
                checkpoint.set(Some(c.clone()));
                ctx.refresh_files();
            }
            if !tasks.alive() {
                return;
            }
            busy.set(false);
            match res {
                // Every file kept: done.
                Ok(c) if c.skipped.is_empty() => on_close.run(()),
                // Some left: named, as the Undo dialog does.
                Ok(c) => {
                    confirming.set(None);
                    left.set(c.skipped);
                    read_marks(false);
                }
                Err(e) => error.set(Some(if e.project_missing() {
                    ctx.failed(&e)
                } else {
                    keep_refusal(i, &e)
                })),
            }
        });
    };
    let keep = move |i: usize| {
        match state().and_then(standing) {
            // The project is that side already: nothing to write.
            Some(s) if s == i => on_close.run(()),
            Some(_) if confirming.get_untracked() != Some(i) && !changed_since().is_empty() => {
                confirming.set(Some(i));
            }
            Some(_) => write(i),
            None => {}
        }
    };
    // A narrow dialog shows one side and A/B to switch, but on Overlay
    // (both, B over A).
    let side_view = move |i: usize| {
        let label = t(if i == 0 { T::TurnBefore } else { T::TurnAfter });
        view! {
            <div class="compare-side turn-compare-side" data-side=if i == 0 { "a" } else { "b" }
                class:narrow-hidden=move || shown.get() != i && modes.view.get() != View::Overlay>
                <div class="compare-side-head">
                    <span class="badge outline">{if i == 0 { "A" } else { "B" }}</span>
                    <strong>{label}</strong>
                    // `changed_since` is against the side the turn stands on.
                    {move || (marked.with(|m| m.as_ref().and_then(|m| standing(m.state))) == Some(i)
                        && !changed_since().is_empty()).then(|| view! {
                        <span class="badge" data-testid="turn-compare-changed-since">{t(T::ChangedSinceTurn)}</span>
                    })}
                    <span class="spacer"></span>
                    <button class="btn small" node_ref=keeps[i]
                        data-testid=if i == 0 { "turn-compare-keep-a" } else { "turn-compare-keep-b" }
                        disabled=move || busy.get() || ctx.live_run.with(Option::is_some)
                            || unavailable(i) || state().and_then(standing).is_none()
                        on:click=move |_| keep(i)>
                        {t(T::KeepThisOne)}
                    </button>
                </div>
                <div class="compare-box" node_ref=fit.node_for(i)>
                    {move || sides[i].with(|s| match s {
                        None if page.with(Option::is_none) => ().into_any(),
                        None => view! { <p class="empty small compare-wait">{t(T::Loading)}</p> }.into_any(),
                        Some(Err(e)) => view! { <p class="error-text small" role="alert">{e.clone()}</p> }.into_any(),
                        Some(Ok(f)) => match f.status {
                            SideStatus::Unavailable => view! {
                                <p class="empty small" data-testid="turn-compare-unavailable">{t(T::SideUnavailable)}</p>
                            }.into_any(),
                            SideStatus::Absent => view! {
                                <p class="empty small" data-testid="turn-compare-absent">
                                    {t(if i == 0 { T::TurnPageAdded } else { T::TurnPageDeleted })}
                                </p>
                            }.into_any(),
                            // From the compare route (#602), never
                            // `srcdoc`: its CSS, images and fonts load
                            // beside it, under the preview CSP.
                            SideStatus::Present => view! {
                                <CompareFrame side=i modes=modes fit=fit linked=linked
                                    title=label.to_owned()
                                    testid=if i == 0 { "turn-compare-frame-a" } else { "turn-compare-frame-b" }
                                    src=f.frame_url.clone().unwrap_or_default()/>
                            }.into_any(),
                        },
                    })}
                </div>
            </div>
        }
    };
    let file_row = move |c: CheckpointChange| {
        let run = run.get_value();
        let thumbs = (is_image(&c.path) && !c.too_large).then(|| {
            let src = |side: &str| {
                format!(
                    "/api/runs/{}/checkpoint/file?path={}&side={side}&raw=1",
                    api::seg(&run),
                    api::seg(&c.path)
                )
            };
            view! {
                <span class="turn-compare-thumbs">
                    {(c.kind != ChangeKind::Added).then(|| view! { <img src=src("before") alt="A" loading="lazy"/> })}
                    {(c.kind != ChangeKind::Deleted).then(|| view! { <img src=src("after") alt="B" loading="lazy"/> })}
                </span>
            }
        });
        view! {
            <li data-path=c.path.clone()>
                <span class="muted">{super::undo_turn::kind_text(c.kind)}</span>" "<code>{c.path.clone()}</code>
                {c.too_large.then(|| view! { " "<span class="muted" data-testid="undo-turn-too-large">{t(T::SkipTooLarge)}</span> })}
                {c.changed_since.then(|| view! { " "<span class="muted" data-testid="turn-compare-file-changed">{t(T::ChangedSinceTurn)}</span> })}
                {c.missing_blob.then(|| view! { " "<span class="muted" data-testid="turn-compare-file-missing">{t(T::SkipFailed)}</span> })}
                {thumbs}
            </li>
        }
    };
    let seg = move |i: usize| {
        view! {
            <button class="seg" role="radio" data-testid=if i == 0 { "turn-compare-show-a" } else { "turn-compare-show-b" }
                aria-checked=move || (shown.get() == i).to_string()
                tabindex=move || super::focus::roving(shown.get() == i)
                class:active=move || shown.get() == i
                on:click=move |_| shown.set(i)>
                {if i == 0 { "A" } else { "B" }}" "{t(if i == 0 { T::TurnBefore } else { T::TurnAfter })}
            </button>
        }
    };
    view! {
        <Modal title=t(T::CompareTurnTitle).to_owned() glyph=Glyph::History class="compare turn-compare"
            testid="turn-compare" on_close=on_close>
            <div class="compare-bar">
                {move || marked.with(|m| m.as_ref().map(|m| changed_pages(&m.changes))).filter(|p| p.len() > 1).map(|pages| view! {
                    <label class="small">{t(T::TurnPage)}" "
                        <select data-testid="turn-compare-page"
                            on:change=live(move |ev| page.set(Some(event_target_value(&ev))))>
                            {pages.into_iter().map(|p| {
                                let selected = page.with_untracked(|s| s.as_deref() == Some(p.as_str()));
                                view! { <option value=p.clone() selected=selected>{p.clone()}</option> }
                            }).collect_view()}
                        </select>
                    </label>
                })}
                <ModeBar modes=modes/>
                <span class="spacer"></span>
                <SlideNav modes=modes linked=linked/>
                <Show when=move || modes.view.get() != View::Overlay>
                    <div class="segmented small turn-compare-switch" role="radiogroup" aria-label=t(T::ShowSide)
                        on:keydown=move |ev| super::focus::group_keys(&ev, true)>
                        {seg(0)}{seg(1)}
                    </div>
                </Show>
            </div>
            <Show when=move || ctx.live_run.with(Option::is_some)>
                <p class="subtle small compare-note" data-testid="turn-compare-wait">{t(T::WaitForAgent)}</p>
            </Show>
            <Show when=move || modes.view.get() != View::Source
                && sides.iter().any(|s| s.with(|s| matches!(s, Some(Ok(f)) if f.status == SideStatus::Present && !f.bridged)))>
                <p class="subtle small compare-note">{t(T::CompareUnlinked)}</p>
            </Show>
            {move || (marked.with(Option::is_some) && page.with(Option::is_none)).then(|| view! {
                <p class="subtle small compare-note" data-testid="turn-compare-no-page">{t(T::TurnNoPage)}</p>
            })}
            <Show when=move || page.with(Option::is_some)>
                <div class="compare-stage turn-compare-stage"
                    class:overlaid=move || modes.view.get() == View::Overlay
                    class:sourced=move || modes.sourced()>
                    {side_view(0)}
                    {side_view(1)}
                </div>
                <Show when=move || modes.view.get() == View::Source>
                    <SourceDiff diff=diff/>
                </Show>
            </Show>
            {move || confirming.get().map(|i| view! {
                <div class="turn-compare-confirm" role="alert" data-testid="turn-compare-confirm">
                    <p>{t(T::KeepLeaveTitle)}</p>
                    <ul>{changed_since().into_iter().map(|p| view! { <li><code>{p}</code></li> }).collect_view()}</ul>
                    <div class="row">
                        <button class="btn ghost small" data-testid="turn-compare-confirm-cancel"
                            on:click=move |_| {
                                confirming.set(None);
                                if let Some(b) = keeps[i].get_untracked() {
                                    let _ = b.focus();
                                }
                            }>{t(T::Cancel)}</button>
                        <button class="btn primary small" data-testid="turn-compare-confirm-keep"
                            disabled=move || busy.get() || ctx.live_run.with(Option::is_some)
                            on:click=move |_| keep(i)>{t(T::KeepLeaveFiles)}</button>
                    </div>
                </div>
            })}
            {move || (!left.with(Vec::is_empty)).then(|| view! {
                <div class="turn-compare-confirm" role="status" data-testid="turn-compare-left"
                    tabindex="-1" node_ref=left_box>
                    <p>{t(T::TurnFilesLeft)}</p>
                    <ul>{left.get().into_iter().map(|s| view! {
                        <li data-path=s.path.clone()><code>{s.path.clone()}</code>" "<span class="muted">{reason_text(s.reason)}</span></li>
                    }).collect_view()}</ul>
                </div>
            })}
            {move || error.get().map(|e| view! { <p class="error-text" role="alert">{e}</p> })}
            <h3 class="small">{t(T::TurnFilesChanged)}</h3>
            <ul class="undo-turn-files" data-testid="turn-compare-files">
                {move || marked.with(|m| m.iter().flat_map(|m| m.changes.clone()).map(file_row).collect_view())}
            </ul>
        </Modal>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(path: &str) -> CheckpointChange {
        CheckpointChange {
            path: path.into(),
            kind: ChangeKind::Modified,
            app_written: false,
            too_large: false,
            changed_since: false,
            missing_blob: false,
        }
    }

    /// #599 c2: the page shown when the turn changed it, else the first
    /// page changed; none when only CSS or images changed.
    #[test]
    fn compare_opens_on_the_page_shown_or_the_first_changed() {
        let changes = [change("a.css"), change("index.html"), change("about.HTML")];
        assert_eq!(
            default_page(&changes, Some("about.html")).as_deref(),
            Some("about.HTML")
        );
        assert_eq!(
            default_page(&changes, Some("other.html")).as_deref(),
            Some("index.html")
        );
        assert_eq!(default_page(&changes, None).as_deref(), Some("index.html"));
        assert_eq!(
            default_page(&[change("a.css"), change("logo.png")], None),
            None
        );
        let mut big = change("big.html");
        big.too_large = true;
        assert_eq!(default_page(&[big.clone()], None), None);
        // A page changed too large to compare is not left for another.
        assert_eq!(
            default_page(&[big, change("a.css")], Some("other.html")),
            None
        );
    }

    /// A turn that renamed the page shown in case only opens on the name
    /// shown, not the one it took away.
    #[test]
    fn a_case_only_rename_opens_on_the_name_shown() {
        let changes = [change("A.html"), change("a.html")];
        assert_eq!(
            default_page(&changes, Some("a.html")).as_deref(),
            Some("a.html")
        );
        assert_eq!(
            default_page(&changes, Some("A.html")).as_deref(),
            Some("A.html")
        );
    }

    /// #602: a turn that changed only what a page loads opens on the page
    /// shown, if a page is shown.
    #[test]
    fn a_turn_of_only_styles_opens_on_the_page_shown() {
        let styles = [change("style.css"), change("img/logo.png")];
        assert_eq!(
            default_page(&styles, Some("deck/Index.html")).as_deref(),
            Some("deck/Index.html")
        );
        assert_eq!(default_page(&styles, Some("notes.md")), None);
        assert_eq!(default_page(&styles, None), None);
    }

    #[test]
    fn keeping_writes_only_the_side_the_project_is_not_on() {
        assert_eq!(standing(CheckpointState::Done), Some(1));
        assert_eq!(standing(CheckpointState::Undone), Some(0));
        for s in [
            CheckpointState::Running,
            CheckpointState::Undoing,
            CheckpointState::Redoing,
            CheckpointState::None,
        ] {
            assert_eq!(standing(s), None);
        }
    }

    /// A refused Keep B is a refused redo, said as one for every reason.
    #[test]
    fn a_refused_keep_names_its_own_way() {
        for reason in ["skipped", "linked", "state"] {
            let e = api::HttpError {
                status: 409,
                code: Some(od_contracts::ErrorCode::TurnNotUndoable),
                message: String::new(),
                request_id: None,
                params: [("reason".to_owned(), reason.to_owned())].into(),
            };
            assert_eq!(
                keep_refusal(1, &e),
                crate::i18n::tf(T::RedoTurnFailed, &[t(T::ErrTurnNotRedoable)]),
                "{reason}"
            );
            assert_eq!(
                keep_refusal(0, &e),
                crate::i18n::tf(T::UndoTurnFailed, &[t(T::ErrTurnNotUndoable)]),
                "{reason}"
            );
        }
    }

    /// #599: a file with no bytes on the side the project is not on turns
    /// that side's keep off, whatever page is shown; the side the project
    /// stands on writes nothing, so its keep stays.
    #[test]
    fn a_missing_blob_turns_off_the_keep_that_writes() {
        let mut broken = change("styles.css");
        broken.missing_blob = true;
        let cp = |state, changes: Vec<CheckpointChange>| TurnCheckpoint {
            run_id: "r".into(),
            project_id: "p".into(),
            state,
            reason: None,
            overlapped: false,
            changes,
            undone: Vec::new(),
            skipped: Vec::new(),
        };
        let done = cp(
            CheckpointState::Done,
            vec![change("index.html"), broken.clone()],
        );
        assert!(keep_lacks_bytes(&done, 0));
        assert!(!keep_lacks_bytes(&done, 1));
        let undone = cp(CheckpointState::Undone, vec![broken]);
        assert!(keep_lacks_bytes(&undone, 1));
        assert!(!keep_lacks_bytes(&undone, 0));
        let fine = cp(CheckpointState::Done, vec![change("index.html")]);
        assert!(!keep_lacks_bytes(&fine, 0));
        let going = cp(CheckpointState::Undoing, vec![change("a.css")]);
        assert!(!keep_lacks_bytes(&going, 0));
    }

    #[test]
    fn images_get_thumbnails_and_pages_frames() {
        assert!(is_image("img/Hero.PNG") && is_image("a.svg") && !is_image("a.css"));
        assert!(is_page("x/Index.HTM") && !is_page("a.css"));
    }
}
