//! Version compare (#526): two versions of a page side by side (scrolling
//! and slides linked), one over the other (a split or an opacity), or as
//! a line diff of their source. Restore either one from here, as from the
//! list.

use super::api;
use super::compare_frames::{
    CompareFrame, Fit, LineDiff, Linked, ModeBar, Modes, SlideNav, SourceDiff, View,
};
use super::icons::{Glyph, icon};
use super::lib_ui::Modal;
use super::studio::StudioCtx;
use super::tasks::Tasks;
use super::versions::{restore_version, versions_url};
use crate::i18n::{T, t, tf};
use leptos::prelude::*;
use od_contracts::{FileVersion, VersionContentResponse, VersionDiffResponse};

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

/// A side's page, as loaded for its frame.
type Page = Option<Result<VersionContentResponse, String>>;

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
    let modes = Modes::new();
    let pages: [RwSignal<Page>; 2] = [RwSignal::new(None), RwSignal::new(None)];
    let diff = RwSignal::new(None::<Result<LineDiff, String>>);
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
                .map(LineDiff::from)
                .map_err(|e| ctx.failed(&e));
            diff.try_set(Some(res));
        });
    }
    let linked = Linked::new(diff, close);
    let fit = Fit::new(ctx);

    let (a, b) = (c.a.clone(), c.b.clone());
    let title = tf(
        T::CompareVersions,
        &[&a.version.to_string(), &b.version.to_string()],
    );
    let frame = move |side: usize, v: FileVersion| {
        let page = pages[side];
        view! {
            {move || page.with(|p| match p {
                None => view! { <p class="empty small compare-wait">{t(T::Loading)}</p> }.into_any(),
                Some(Err(e)) => view! { <p class="error-text small" role="alert">{e.clone()}</p> }.into_any(),
                Some(Ok(r)) => view! {
                    <CompareFrame side=side modes=modes fit=fit linked=linked
                        title=tf(T::VersionLabel, &[&v.version.to_string()])
                        testid=if side == 0 { "compare-frame-a" } else { "compare-frame-b" }
                        srcdoc=r.content.clone()/>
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
    view! {
        <Modal title=title glyph=Glyph::History class="compare" testid="compare" on_close=close>
            <div class="compare-bar">
                <ModeBar modes=modes/>
                <span class="spacer"></span>
                <SlideNav modes=modes linked=linked/>
            </div>
            <Show when=move || unlinked() && modes.view.get() != View::Source>
                <p class="subtle small compare-note">{t(T::CompareUnlinked)}</p>
            </Show>
            <div
                class="compare-stage"
                class:overlaid=move || modes.view.get() == View::Overlay
                class:sourced=move || modes.sourced()
            >
                <div class="compare-side">
                    {head(0, a.clone())}
                    <div class="compare-box" node_ref=fit.node>{frame(0, a.clone())}</div>
                </div>
                <div class="compare-side">
                    {head(1, b.clone())}
                    <div class="compare-box">{frame(1, b.clone())}</div>
                </div>
            </div>
            <Show when=move || modes.view.get() == View::Source>
                <SourceDiff diff=diff/>
            </Show>
        </Modal>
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
}
