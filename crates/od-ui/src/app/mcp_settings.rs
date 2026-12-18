//! Integrations ▸ MCP servers (spec 1.5): declare stdio or HTTP servers for
//! the agent, test them, sign in with OAuth. Servers are edited as JSON so
//! env and header entries (shown masked by the daemon) round-trip untouched.
//! A change is saved as it is made (no Save button): an add, a remove, a
//! field left, a switch. A server still missing its command or URL waits,
//! and a failed save keeps what was typed.

use super::icons::{Glyph, icon};
use super::tasks::{Tasks, live};
use super::{api, desktop};
use crate::i18n::{T, t, tf};
use crate::turns::Turns;
use leptos::prelude::*;
use serde_json::{Value, json};
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq)]
enum Probe {
    Ok(usize),
    NeedsAuth,
    Failed(String),
    Browser,
}

fn field(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// The server as `PUT /api/mcp/servers` takes it (no status fields).
fn for_save(v: &Value) -> Value {
    let mut v = v.clone();
    if let Some(o) = v.as_object_mut() {
        o.remove("oauth");
    }
    v
}

/// Whether `servers` would save as `saved`: the sign-in state (`oauth`,
/// changed by Sign out) is not part of the list.
fn same_as_saved(servers: &[Value], saved: &[Value]) -> bool {
    servers.iter().map(for_save).eq(saved.iter().map(for_save))
}

/// The first server the daemon would refuse for a missing command (stdio)
/// or URL (HTTP): one just added, or switched. Its id, or its place.
fn first_unfinished(servers: &[Value]) -> Option<String> {
    servers.iter().enumerate().find_map(|(i, s)| {
        let need = if s["transport"] == "http" {
            "url"
        } else {
            "command"
        };
        field(s, need).trim().is_empty().then(|| {
            let id = field(s, "id");
            if id.trim().is_empty() {
                format!("#{}", i + 1)
            } else {
                id
            }
        })
    })
}

#[derive(Debug, Clone, PartialEq)]
enum Status {
    Saved,
    /// A server is missing its command or URL: nothing sent yet.
    Waiting(String),
    Failed(String),
}

/// The servers of Integrations ▸ MCP, shared by the list and the catalog's
/// Add, and saved as they change.
#[derive(Clone, Copy)]
pub struct McpServers {
    servers: RwSignal<Vec<Value>>,
    /// The list as last loaded or saved.
    saved: RwSignal<Vec<Value>>,
    /// The first read landed: an Add before it would be undone by it. A
    /// failed read leaves it off: the empty list shown is not the user's,
    /// and a save of it would replace every server they have.
    loaded: RwSignal<bool>,
    /// Why the read failed, shown with Try again.
    load_error: RwSignal<Option<String>>,
    /// Saves sent and not answered yet: the daemon may still have an older
    /// list, so a test waits for them.
    in_flight: RwSignal<u32>,
    status: RwSignal<Option<Status>>,
    /// Saves reach the daemon one at a time, in the order they were made.
    turns: StoredValue<Arc<Turns>>,
    tasks: Tasks,
}

impl McpServers {
    /// Call in the page: it outlives the tabs, so a save's answer lands.
    pub fn new() -> Self {
        let tasks = Tasks::here();
        let this = Self {
            servers: RwSignal::new(Vec::new()),
            saved: RwSignal::new(Vec::new()),
            loaded: RwSignal::new(false),
            load_error: RwSignal::new(None),
            in_flight: RwSignal::new(0),
            status: RwSignal::new(None),
            turns: StoredValue::new(Arc::new(Turns::default())),
            tasks,
        };
        this.load();
        this
    }

    /// Reads the list. Only a read that lands turns on Add and saves.
    fn load(self) {
        self.load_error.set(None);
        self.tasks.spawn(async move {
            match api::get::<Value>("/api/mcp/servers").await {
                Ok(r) => {
                    let list = r["servers"].as_array().cloned().unwrap_or_default();
                    self.saved.set(list.clone());
                    self.servers.set(list);
                    self.loaded.set(true);
                }
                Err(e) => self
                    .load_error
                    .set(Some(api::failure(T::McpLoadFailed, &e))),
            }
        });
    }

    /// Whether a server with this id is in the list.
    pub fn has(self, id: &str) -> bool {
        self.servers
            .with_untracked(|s| s.iter().any(|v| v["id"] == id))
    }

    /// Adds `server` (in `PUT` shape) and saves; whether it did. Nothing
    /// before the list is read: a save of it would replace theirs.
    pub fn add(self, server: Value) -> bool {
        if !self.loaded.get_untracked() {
            return false;
        }
        self.servers.update(|s| s.push(server));
        self.commit();
        true
    }

    pub fn loaded(self) -> bool {
        self.loaded.get()
    }

    /// Saves the list if it changed. The work runs to its end after the
    /// page goes; only its answer waits for the page.
    fn commit(self) {
        let unsaved = self
            .servers
            .with_untracked(|s| self.saved.with_untracked(|v| !same_as_saved(s, v)));
        if !unsaved {
            if matches!(self.status.get_untracked(), Some(Status::Waiting(_))) {
                self.status.set(None);
            }
            return;
        }
        if let Some(name) = self.servers.with_untracked(|s| first_unfinished(s)) {
            self.status.set(Some(Status::Waiting(name)));
            return;
        }
        let sent: Vec<Value> = self
            .servers
            .with_untracked(|s| s.iter().map(for_save).collect());
        let body = json!({ "servers": sent });
        let turn = self.turns.with_value(|t| t.take());
        self.in_flight.update(|n| *n += 1);
        let work = async move {
            turn.ready().await;
            let res = api::put::<_, Value>("/api/mcp/servers", &body).await;
            (turn.is_last(), res)
        };
        self.tasks.spawn_then(work, move |(last, res)| {
            self.in_flight.update(|n| *n = n.saturating_sub(1));
            // A save made after this one holds this one's change.
            if !last {
                return;
            }
            match res {
                Ok(r) => {
                    let list = r["servers"].as_array().cloned().unwrap_or_default();
                    // The fields are not set again from the answer: a field
                    // set while another is typed in loses what is typed.
                    // Only the sign-in state, which a new URL drops.
                    let signed_in = |l: &[Value]| -> Vec<Value> {
                        l.iter().map(|v| v["oauth"]["connected"].clone()).collect()
                    };
                    let now = self.servers.with_untracked(|s| signed_in(s));
                    if now.len() == list.len() && now != signed_in(&list) {
                        self.servers.update(|s| {
                            for (v, r) in s.iter_mut().zip(&list) {
                                v["oauth"] = r["oauth"].clone();
                            }
                        });
                    }
                    self.saved.set(list);
                    self.status.set(Some(Status::Saved));
                }
                Err(e) => self
                    .status
                    .set(Some(Status::Failed(api::failure(T::MdSaveFailed, &e)))),
            }
        });
    }
}

#[component]
pub fn McpSection(list: McpServers) -> impl IntoView {
    let servers = list.servers;
    let rows = Memo::new(move |_| servers.with(Vec::len));
    let add = move |_| {
        if !list.loaded.get_untracked() {
            return;
        }
        servers.update(|s| {
            let n = s.len() + 1;
            s.push(json!({"id": format!("server-{n}"), "transport": "stdio", "command": "", "enabled": true}));
        });
        list.commit();
    };
    let commit = Callback::new(move |()| list.commit());

    view! {
        <p class="muted section-lead">{t(T::McpIntro)}</p>
        {move || list.load_error.get().map(|e| view! {
            <p class="error-text small row" role="alert" data-testid="mcp-load-failed">
                <span class="grow">{e}</span>
                <button class="btn small" data-testid="mcp-load-retry" on:click=move |_| list.load()>{t(T::TryAgain)}</button>
            </p>
        })}
        <div class="mcp-list" data-testid="mcp-servers">
            // Rows are rebuilt only when their number changes: an edit or a
            // save must not reset a row (and the test result it shows).
            {move || {
                let count = rows.get();
                if count == 0 {
                    return view! {
                        <div class="card empty-state compact">
                            <span class="empty-icon">{icon(Glyph::Mcp)}</span>
                            <p>{t(T::McpNoServers)}</p>
                            <button class="btn" data-testid="mcp-add" disabled=move || !list.loaded() on:click=add>{icon(Glyph::Add)}{t(T::McpAdd)}</button>
                        </div>
                    }.into_any();
                }
                (0..count).map(|i| view! { <McpRow list=list index=i commit=commit/> }).collect_view().into_any()
            }}
        </div>
        <div class="row end tight">
            <span class="grow small" role="status">
                {move || match list.status.get() {
                    Some(Status::Saved) => view! { <span class="ok-text" data-testid="mcp-saved">{icon(Glyph::Check)}{t(T::Saved)}</span> }.into_any(),
                    Some(Status::Waiting(name)) => view! { <span class="muted" data-testid="mcp-waiting">{tf(T::McpNotSavedYet, &[&name])}</span> }.into_any(),
                    Some(Status::Failed(e)) => view! { <span class="error-text" data-testid="mcp-error">{e}</span> }.into_any(),
                    None => ().into_any(),
                }}
            </span>
            <Show when=move || rows.get() != 0>
                <button class="btn" data-testid="mcp-add" disabled=move || !list.loaded() on:click=add>{icon(Glyph::Add)}{t(T::McpAdd)}</button>
            </Show>
        </div>
    }
}

/// `commit`: saves the list, after every change made here.
#[component]
fn McpRow(list: McpServers, index: usize, commit: Callback<()>) -> impl IntoView {
    let servers = list.servers;
    let section = list.tasks;
    let tasks = Tasks::here();
    let probe = RwSignal::new(None::<Probe>);
    let get = move |key: &'static str| {
        move || servers.with(|s| s.get(index).map(|v| field(v, key)).unwrap_or_default())
    };
    let set = move |key: &'static str, value: Value| {
        servers.update(|s| {
            if let Some(o) = s.get_mut(index).and_then(Value::as_object_mut) {
                o.insert(key.to_owned(), value);
            }
        });
        commit.run(());
    };
    let id = move || get("id")();
    let is_http = move || get("transport")() == "http";
    let oauth = move || get("auth")() == "oauth";
    let connected = move || {
        servers.with(|s| {
            s.get(index)
                .and_then(|v| v["oauth"]["connected"].as_bool())
                .unwrap_or(false)
        })
    };
    let switch_transport = move |http: bool| {
        servers.update(|s| {
            if let Some(o) = s.get_mut(index).and_then(Value::as_object_mut) {
                for k in ["command", "args", "env", "url", "headers", "auth"] {
                    o.remove(k);
                }
                o.insert(
                    "transport".into(),
                    json!(if http { "http" } else { "stdio" }),
                );
                o.insert(if http { "url" } else { "command" }.into(), json!(""));
            }
        });
        commit.run(());
    };
    let run_test = move || {
        let url = format!("/api/mcp/servers/{}/test", api::seg(&id()));
        tasks.spawn(async move {
            probe.set(Some(match api::post::<_, Value>(&url, &json!({})).await {
                Ok(r) if r["ok"] == true => Probe::Ok(r["tools"].as_array().map_or(0, Vec::len)),
                Ok(r) if r["needsAuth"] == true => Probe::NeedsAuth,
                Ok(r) => Probe::Failed(field(&r, "error")),
                Err(e) => Probe::Failed(api::failure(T::TestRunFailed, &e)),
            }));
        });
    };
    // A test reads the daemon's list: while a save of this page is on its
    // way, it waits for it. The button stays on, as leaving a field for it
    // starts that save (it would turn off under the pointer).
    let test_waiting = RwSignal::new(false);
    Effect::new(move |_| {
        if test_waiting.get() && list.in_flight.get() == 0 {
            test_waiting.set(false);
            // Not saved (a server unfinished, a failed save): the daemon
            // does not have what is shown, so no test.
            if matches!(list.status.get_untracked(), Some(Status::Saved) | None) {
                run_test();
            }
        }
    });
    let test = move |_| {
        probe.set(None);
        test_waiting.set(true);
    };
    let sign_in = move |_| {
        let url = format!("/api/mcp/servers/{}/oauth/start", api::seg(&id()));
        let on_desktop = desktop::is_desktop();
        tasks.spawn(async move {
            match api::post::<_, Value>(&url, &json!({"open": on_desktop})).await {
                Ok(r) => {
                    if !on_desktop && let Some(w) = web_sys::window() {
                        let _ = w.open_with_url_and_target(&field(&r, "authorizeUrl"), "_blank");
                    }
                    probe.set(Some(Probe::Browser));
                }
                Err(e) => probe.set(Some(Probe::Failed(api::failure(T::McpSignInFailed, &e)))),
            }
        });
    };
    // Signed out only once the daemon dropped the token (#442): a refused
    // DELETE (a token file it cannot read, the daemon away) keeps the
    // token in use, so the row still says signed in and why. The row is
    // found by id: the list may have changed while the request ran.
    let sign_out = move |_| {
        let sid = id();
        let url = format!("/api/mcp/servers/{}/oauth", api::seg(&sid));
        section.spawn(async move {
            match api::delete::<Value>(&url).await {
                Ok(_) => servers.update(|s| {
                    if let Some(v) = s.iter_mut().find(|v| field(v, "id") == sid) {
                        v["oauth"] = json!({"connected": false});
                    }
                }),
                Err(e) => {
                    // The row may be gone (rebuilt) by now; the list's task
                    // outlives it.
                    probe.try_set(Some(Probe::Failed(api::failure(T::McpSignOutFailed, &e))));
                }
            }
        });
    };
    let remove = move |_| {
        servers.update(|s| {
            if index < s.len() {
                s.remove(index);
            }
        });
        commit.run(());
    };

    view! {
        <div class="card padded mcp-server" data-testid="mcp-server">
            <div class="row mcp-head">
                <label class="field grow">
                    <span>{t(T::McpId)}</span>
                    <input class="input mono" data-testid="mcp-id" prop:value=id on:change=live(move |ev| set("id", json!(event_target_value(&ev))))/>
                </label>
                <div class="segmented small transport">
                    <button class="seg" class:active=move || !is_http() on:click=move |_| switch_transport(false)>"stdio"</button>
                    <button class="seg" class:active=is_http data-testid="mcp-http" on:click=move |_| switch_transport(true)>"HTTP"</button>
                </div>
                <label class="switch">
                    <input type="checkbox"
                        prop:checked=move || servers.with(|s| s.get(index).and_then(|v| v["enabled"].as_bool()).unwrap_or(true))
                        on:change=live(move |ev| set("enabled", json!(event_target_checked(&ev))))/>
                    <span>{t(T::RoutineEnabled)}</span>
                </label>
            </div>
            <Show
                when=is_http
                fallback=move || view! {
                    <label class="field">
                        <span>{t(T::McpCommand)}</span>
                        <input class="input mono" data-testid="mcp-command" prop:value=get("command") on:change=live(move |ev| set("command", json!(event_target_value(&ev))))/>
                    </label>
                    <label class="field">
                        <span>{t(T::McpArgs)}</span>
                        <textarea class="input mono" rows="2" data-testid="mcp-args"
                            prop:value=move || servers.with(|s| s.get(index).and_then(|v| v["args"].as_array().cloned()).unwrap_or_default()
                                .iter().filter_map(|a| a.as_str().map(str::to_owned)).collect::<Vec<_>>().join("\n"))
                            on:change=live(move |ev| {
                                let args: Vec<String> = event_target_value(&ev).lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_owned).collect();
                                set("args", json!(args));
                            })></textarea>
                    </label>
                }
            >
                <label class="field">
                    <span>{t(T::McpUrl)}</span>
                    <input class="input mono" data-testid="mcp-url" prop:value=get("url") on:change=live(move |ev| set("url", json!(event_target_value(&ev))))/>
                </label>
                <label class="radio-row">
                    <input type="checkbox" prop:checked=oauth on:change=live(move |ev| set("auth", json!(if event_target_checked(&ev) { "oauth" } else { "none" })))/>
                    <span>{t(T::McpUseOauth)}</span>
                </label>
            </Show>
            <div class="row mcp-actions">
                <button class="btn small" data-testid="mcp-test" aria-busy=move || test_waiting.get().to_string() on:click=test>{icon(Glyph::Play)}{t(T::McpTest)}</button>
                <Show when=move || is_http() && oauth()>
                    {move || if connected() {
                        view! {
                            <span class="ok-text small">{t(T::McpSignedIn)}</span>
                            <button class="btn small" data-testid="mcp-sign-out" on:click=sign_out>{t(T::McpSignOut)}</button>
                        }.into_any()
                    } else {
                        view! { <button class="btn small" data-testid="mcp-connect" on:click=sign_in>{t(T::McpConnect)}</button> }.into_any()
                    }}
                </Show>
                <span class="grow small" data-testid="mcp-probe">
                    {move || probe.get().map(|p| match p {
                        Probe::Ok(n) => view! { <span class="ok-text">{tf(T::McpTestOk, &[&n.to_string()])}</span> }.into_any(),
                        Probe::NeedsAuth => view! { <span class="error-text">{t(T::McpNeedsAuth)}</span> }.into_any(),
                        Probe::Browser => view! { <span class="muted">{t(T::McpFinishInBrowser)}</span> }.into_any(),
                        Probe::Failed(e) => view! { <span class="error-text">{e}</span> }.into_any(),
                    })}
                </span>
                <button class="btn small ghost danger" data-testid="mcp-remove" on:click=remove>{icon(Glyph::Delete)}{t(T::Remove)}</button>
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::{first_unfinished, same_as_saved};
    use serde_json::json;

    #[test]
    fn signing_out_is_not_a_change_to_save() {
        let saved =
            [json!({"id": "a", "transport": "http", "url": "u", "oauth": {"connected": true}})];
        let signed_out =
            [json!({"id": "a", "transport": "http", "url": "u", "oauth": {"connected": false}})];
        assert!(same_as_saved(&signed_out, &saved));
        let edited = [json!({"id": "a", "transport": "http", "url": "v"})];
        assert!(!same_as_saved(&edited, &saved));
        assert!(!same_as_saved(&[], &saved), "a removed server is a change");
    }

    #[test]
    fn a_server_without_its_command_or_url_waits() {
        let done = json!({"id": "a", "transport": "stdio", "command": "x"});
        let web = json!({"id": "w", "transport": "http", "url": "https://x"});
        assert_eq!(first_unfinished(&[done.clone(), web.clone()]), None);
        let new = json!({"id": "server-3", "transport": "stdio", "command": " "});
        assert_eq!(first_unfinished(&[done, new]).as_deref(), Some("server-3"));
        let switched = json!({"id": "", "transport": "http", "url": "", "command": "x"});
        assert_eq!(first_unfinished(&[web, switched]).as_deref(), Some("#2"));
    }
}
