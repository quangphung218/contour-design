//! App-wide state shared through context: settings, agents, the leave
//! question, notices. Moved from `od-ui/src/app/mod.rs` (#581).

use crate::events::AgentInfo;
use crate::events::AgentsResponse;
use crate::i18n::{Locale, T};
use crate::settings::AppConfig;
use crate::turns::{Turn, Turns};
use crate::{api, drafts, leave_guard, tasks};
use leptos::prelude::*;
use std::sync::Arc;

/// App-wide state shared through context.
#[derive(Clone, Copy)]
pub struct Shell {
    /// `None` until `/api/app-config` answered.
    pub config: RwSignal<Option<AppConfig>>,
    /// Requests that read or write `config`, sent one at a time in call
    /// order: an answer never replaces the copy after a later one did.
    config_turns: StoredValue<Arc<Turns>>,
    /// Detected agents; `Err` when detection is unavailable.
    pub agents: RwSignal<Option<Result<Vec<AgentInfo>, String>>>,
    /// UI language; the whole app re-renders when it changes.
    pub locale: RwSignal<Locale>,
    /// Command palette (Cmd/Ctrl+K) open.
    pub palette: RwSignal<bool>,
    /// Keyboard shortcuts help (`?`) open.
    pub shortcuts: RwSignal<bool>,
    /// Whether leaving the page would lose work (`leave_guard`).
    pub(crate) unsaved: RwSignal<Option<Callback<(), Vec<String>>>>,
    /// Where the user asked to go while work would be lost: the leave
    /// question is open.
    pub(crate) leaving: RwSignal<Option<leave_guard::Leave>>,
    /// The page is about to unload on purpose: `beforeunload` stays quiet.
    pub(crate) released: StoredValue<bool>,
    /// A failure of work that outlived the screen that started it (Home's
    /// uploads once the user went on), shown whichever screen is up.
    pub notice: RwSignal<Option<String>>,
    /// Comments being sent, by draft session: a Studio left meanwhile
    /// releases its drafts' images once they are saved (`drafts`).
    pub draft_sends: StoredValue<drafts::Sends>,
    /// Projects the daemon said do not exist (deleted, or a wrong link):
    /// every call on one adds it (`api::watch_gone`), every screen reads
    /// it from here.
    pub gone: RwSignal<std::collections::HashSet<String>>,
    /// New Design (⌘N, File ▸ New Design, the palette): Home focuses its
    /// brief once it shows, after a leave question too (#451).
    pub focus_brief: RwSignal<bool>,
}

impl Shell {
    /// The shell of a new window: no settings or agents yet.
    pub fn new() -> Self {
        Self {
            config: RwSignal::new(None),
            config_turns: StoredValue::new(Arc::default()),
            agents: RwSignal::new(None),
            locale: RwSignal::new(locale_of(&AppConfig::default())),
            palette: RwSignal::new(false),
            shortcuts: RwSignal::new(false),
            unsaved: RwSignal::new(None),
            leaving: RwSignal::new(None),
            released: StoredValue::new(false),
            notice: RwSignal::new(None),
            gone: RwSignal::new(std::collections::HashSet::new()),
            draft_sends: StoredValue::new(drafts::Sends::default()),
            focus_brief: RwSignal::new(false),
        }
    }

    pub fn get() -> Self {
        expect_context::<Self>()
    }

    /// The first read of settings, at start-up.
    pub fn load_config(self) {
        tasks::detached(async move {
            let turn = self.config_turn();
            turn.ready().await;
            // A daemon without settings yet still gets a usable UI.
            let config = api::get::<AppConfig>("/api/app-config")
                .await
                .unwrap_or_default();
            self.set_locale(locale_of(&config));
            self.keep_config(&turn, config);
        });
    }

    /// Saves settings and updates the shared copy with what the daemon kept.
    /// `next` is the shared copy with the caller's change; only the keys
    /// that differ from that copy are sent, so a window opened before
    /// another one saved does not put the other window's values back
    /// (QA-108). The copy takes `next` before the answer: a second save
    /// made meanwhile is built from it and diffs against it, else it would
    /// send nothing; a failed save reads the daemon's values back. The
    /// `PUT` waits for the requests on `config` made before it.
    pub async fn save_config(self, next: AppConfig) -> Result<(), String> {
        let turn = self.config_turn();
        let patch = self.config.with_untracked(|base| {
            next.patch_since(base.as_ref().unwrap_or(&AppConfig::default()))
        });
        self.config.set(Some(next));
        turn.ready().await;
        let saved: AppConfig = match api::put("/api/app-config", &patch).await {
            Ok(saved) => saved,
            Err(e) => {
                drop(turn);
                self.reload_config().await;
                return Err(api::failure(T::MdSaveFailed, &e));
            }
        };
        self.set_locale(locale_of(&saved));
        self.keep_config(&turn, saved);
        Ok(())
    }

    /// Re-reads settings after a route that writes them on its own (project
    /// locations), so the next [`Shell::save_config`] does not send back
    /// the old values. The `GET` waits for the requests on `config` made
    /// before it, so it never answers with settings older than a save of
    /// this window still on its way (QA-108).
    pub async fn reload_config(self) {
        let turn = self.config_turn();
        turn.ready().await;
        if let Ok(config) = api::get::<AppConfig>("/api/app-config").await {
            self.keep_config(&turn, config);
        }
    }

    /// Puts `dir` first among the recent working folders. The daemon adds
    /// it under its config lock: a whole list sent from here would drop a
    /// folder another window added meanwhile (QA-108).
    pub async fn add_recent_dir(self, dir: &str) -> Result<(), String> {
        let turn = self.config_turn();
        turn.ready().await;
        let body = serde_json::json!({ "path": dir });
        let saved: AppConfig = api::post("/api/app-config/recent-dirs", &body)
            .await
            .map_err(|e| api::failure(T::MdSaveFailed, &e))?;
        self.keep_config(&turn, saved);
        Ok(())
    }

    /// A place in the queue of requests on `config`, taken when called.
    fn config_turn(self) -> Turn {
        self.config_turns.with_value(Turns::take)
    }

    /// The daemon's answer becomes the shared copy unless a request on it
    /// was made after `turn`: that one's answer is newer, and until it
    /// comes the copy holds the change it sends.
    fn keep_config(self, turn: &Turn, config: AppConfig) {
        if turn.is_last() {
            self.config.set(Some(config));
        }
    }

    /// Switches the language; a no-op (no re-render) when unchanged.
    fn set_locale(self, locale: Locale) {
        if self.locale.get_untracked() != locale {
            self.locale.set(locale);
        }
    }

    pub fn reload_agents(self) {
        tasks::detached(async move {
            let res = api::get::<AgentsResponse>("/api/agents")
                .await
                .map(|r| r.agents)
                .map_err(|e| e.to_string());
            self.agents.set(Some(res));
        });
    }

    /// Onboarding ▸ Check again: the daemon reads the login shell's `PATH`
    /// again first, so an agent installed while the app runs is found.
    pub async fn rescan_agents(self) {
        let res = api::post::<_, AgentsResponse>("/api/agents/rescan", &serde_json::json!({}))
            .await
            .map(|r| r.agents)
            .map_err(|e| e.to_string());
        self.agents.set(Some(res));
    }

    /// The agent runs use: the configured one, else the first available.
    pub fn agent_id(self) -> Option<String> {
        let configured = self
            .config
            .with_untracked(|c| c.as_ref().and_then(|c| c.agent_id.clone()));
        configured.or_else(|| {
            self.agents.with_untracked(|a| match a {
                Some(Ok(list)) => list.iter().find(|a| a.available).map(|a| a.id.clone()),
                _ => None,
            })
        })
    }
}

/// The configured language, else the browser's.
fn locale_of(config: &AppConfig) -> Locale {
    config
        .locale
        .clone()
        .or_else(|| web_sys::window().and_then(|w| w.navigator().language()))
        .map(|tag| Locale::parse(&tag))
        .unwrap_or_default()
}

impl Default for Shell {
    fn default() -> Self {
        Self::new()
    }
}
