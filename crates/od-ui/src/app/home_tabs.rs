//! Home below the composer (track C2-chat-home): the entry tabs, Designs
//! and Templates. Design systems and image or video templates have their
//! pages (and the composer's pickers): one place per job. Connectors are
//! N/A (no cloud). The tab picked is remembered per browser; until one is,
//! Home opens on Designs once the user has any, else on Templates.
//! "Recent projects" shows under Templates only: Designs lists them already.

use super::api;
use super::icons::{Glyph, icon};
use crate::i18n::{T, t};
use leptos::prelude::*;
use od_contracts::{Project, ProjectsResponse};

const TAB_KEY: &str = "od.home.tab";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Designs,
    Templates,
}

impl Tab {
    const ALL: [Self; 2] = [Self::Designs, Self::Templates];

    fn key(self) -> &'static str {
        match self {
            Self::Designs => "designs",
            Self::Templates => "templates",
        }
    }

    fn label(self) -> &'static str {
        t(match self {
            Self::Designs => T::HomeTabDesigns,
            Self::Templates => T::HomeTabTemplates,
        })
    }

    fn glyph(self) -> Glyph {
        match self {
            Self::Designs => Glyph::Projects,
            Self::Templates => Glyph::Grid,
        }
    }

    fn parse(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.key() == key)
    }
}

fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok()?
}

/// The tabs; `templates` is the existing gallery. A tab remembered from
/// before (Design systems, Image or Video templates) opens as none picked.
#[component]
pub fn HomeTabs(#[prop(into)] templates: ViewFn) -> impl IntoView {
    // The tab picked by hand, remembered per browser.
    let picked = RwSignal::new(
        storage()
            .and_then(|s| s.get_item(TAB_KEY).ok().flatten())
            .and_then(|k| Tab::parse(&k)),
    );
    let designs = designs();
    // None picked: a returning user lands on their designs, a new one on
    // the templates. `None` while the list loads: no tab shown yet, so
    // the page does not open on Templates and jump.
    let tab = Memo::new(move |_| {
        picked
            .get()
            .or_else(|| designs.get().map(|list| default_tab(!list.is_empty())))
    });
    let pick = move |k: Tab| {
        picked.set(Some(k));
        if let Some(s) = storage() {
            let _ = s.set_item(TAB_KEY, k.key());
        }
    };
    view! {
        <section class="home-section home-tabs" data-testid="home-tabs">
            <div class="segmented" role="tablist" on:keydown=move |ev| super::focus::group_keys(&ev, true) aria-label=t(T::HomeTabsLabel)>
                {Tab::ALL.into_iter().map(|k| view! {
                    <button class="seg" role="tab" data-testid=format!("home-tab-{}", k.key())
                        aria-selected=move || (tab.get() == Some(k)).to_string()
                        tabindex=move || super::focus::roving(tab.get().map_or(k == Tab::Designs, |t| t == k))
                        class:active=move || tab.get() == Some(k)
                        on:click=move |_| pick(k)>
                        {icon(k.glyph())}<span class="seg-label">{k.label()}</span>
                    </button>
                }).collect_view()}
            </div>
            <div class="home-tab-panel" role="tabpanel" data-testid="home-tab-panel" data-tab=move || tab.get().map(Tab::key)>
                {move || match tab.get() {
                    None => view! { <div class="skeleton card-skeleton"></div> }.into_any(),
                    Some(Tab::Templates) => templates.run(),
                    Some(Tab::Designs) => view! { <DesignsTab projects=designs/> }.into_any(),
                }}
            </div>
        </section>
        // Designs is the recent projects already: not twice.
        <Show when=move || tab.get() == Some(Tab::Templates)>
            <super::projects::RecentStrip/>
        </Show>
    }
}

/// The tab Home opens on when none was picked by hand: the user's
/// designs once there are some, else the templates to start from.
fn default_tab(has_designs: bool) -> Tab {
    if has_designs {
        Tab::Designs
    } else {
        Tab::Templates
    }
}

/// The user's designs, newest first, without the media library.
fn designs() -> LocalResource<Vec<Project>> {
    LocalResource::new(|| async {
        let mut list = api::get::<ProjectsResponse>("/api/projects")
            .await
            .map(|r| r.projects)
            .unwrap_or_default();
        list.retain(|p| {
            p.metadata.as_ref().and_then(|m| m.intent.as_deref()) != Some("media-library")
        });
        list.sort_by_key(|a| std::cmp::Reverse(a.updated_at));
        list
    })
}

/// The user's designs, newest first (the full list lives on Projects).
#[component]
fn DesignsTab(projects: LocalResource<Vec<Project>>) -> impl IntoView {
    move || {
        let list = projects.get().unwrap_or_default();
        if list.is_empty() {
            return view! {
                <div class="empty-state compact">
                    <span class="empty-icon">{icon(Glyph::Projects)}</span>
                    <p>{t(T::HomeNoDesigns)}</p>
                </div>
            }
            .into_any();
        }
        view! {
            // The Projects card, small: one look for a project everywhere.
            <div class="project-grid small home-designs">
                {list.into_iter().take(12).map(|p| view! {
                    <super::projects::ProjectCard project=p testid="home-design"/>
                }).collect_view()}
                <a class="btn ghost small home-all" href="/projects">{t(T::HomeAllDesigns)}{icon(Glyph::ArrowRight)}</a>
            </div>
        }
        .into_any()
    }
}

#[cfg(test)]
mod tests {
    use super::{Tab, default_tab};

    #[test]
    fn a_returning_user_opens_on_their_designs() {
        assert_eq!(default_tab(true), Tab::Designs);
        assert_eq!(default_tab(false), Tab::Templates);
    }

    #[test]
    fn a_tab_home_no_longer_has_opens_as_none_picked() {
        assert_eq!(Tab::parse("designs"), Some(Tab::Designs));
        assert_eq!(Tab::parse("templates"), Some(Tab::Templates));
        for gone in ["design-systems", "image", "video"] {
            assert_eq!(Tab::parse(gone), None, "{gone}");
        }
    }
}
