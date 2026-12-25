//! API provider (BYOK) form, shared by Settings and onboarding: preset,
//! base URL, key (never shown back: the daemon keeps it and answers with a
//! hint), model with "Fetch models", "Test" and save. Saving also makes
//! the BYOK agent the one runs use.

use super::icons::{Glyph, icon};
use super::tasks::{Tasks, live};
use super::{Shell, api};
use crate::byok::{self, PRESETS};
use crate::i18n::{T, t, tf};
use leptos::prelude::*;
use serde_json::{Value, json};

/// What a connection test answered (`POST /api/test/connection`).
#[derive(Debug, Clone, PartialEq)]
pub enum TestState {
    Running,
    Done(Value),
    Failed(String),
}

/// The page runs on a Mac (the daemon is on the same machine).
pub(crate) fn on_mac() -> bool {
    web_sys::window()
        .and_then(|w| w.navigator().user_agent().ok())
        .is_some_and(|ua| ua.contains("Mac OS"))
}

/// Whether `v` is an agent test that timed out on a Mac: there the usual
/// cause is a macOS permission dialog the agent waits on (QA-112), not the
/// agent itself.
#[must_use]
pub fn agent_timed_out_on_mac(v: &Value, mac: bool) -> bool {
    mac && v["kind"] == "timeout" && !v["agentName"].as_str().unwrap_or_default().is_empty()
}

/// One line describing a test result, as the original's copy. `mac`: the
/// page runs on a Mac.
#[must_use]
pub fn describe_test(v: &Value, mac: bool) -> (bool, String) {
    let ms = v["latencyMs"].as_u64().unwrap_or(0).to_string();
    let detail = v["detail"].as_str().unwrap_or_default();
    let model = v["model"].as_str().unwrap_or_default();
    let name = v["agentName"].as_str().unwrap_or_default();
    if v["ok"] == true {
        let text = if name.is_empty() {
            t(T::TestSuccessApi).to_owned()
        } else {
            tf(T::TestSuccessCli, &[name])
        };
        return (true, text);
    }
    let text = match v["kind"].as_str().unwrap_or_default() {
        "auth_failed" => t(T::TestAuthFailed).to_owned(),
        "forbidden" => tf(T::TestForbidden, &[detail]),
        "not_found_model" => tf(T::TestNotFoundModel, &[model]),
        "invalid_base_url" => tf(T::TestInvalidBaseUrl, &[detail]),
        "rate_limited" => t(T::TestRateLimited).to_owned(),
        "out_of_credit" => t(T::RunProviderCredit).to_owned(),
        "timeout" if agent_timed_out_on_mac(v, mac) => tf(T::TestTimeoutMac, &[&ms]),
        "timeout" => tf(T::TestTimeout, &[&ms]),
        "agent_not_installed" => tf(T::TestAgentMissing, &[name]),
        "agent_spawn_failed" => tf(T::TestAgentSpawn, &[name, detail]),
        _ => tf(T::TestUnknown, &[detail]),
    };
    (false, text)
}

/// The test result line.
#[component]
pub fn TestResultLine(state: RwSignal<Option<TestState>>, testid: &'static str) -> impl IntoView {
    view! {
        <span class="test-result small" data-testid=testid role="status">
            {move || state.get().map(|s| match s {
                TestState::Running => view! { <span class="muted"><span class="spinner"></span>{t(T::TestRunning)}</span> }.into_any(),
                TestState::Done(v) => {
                    let (ok, text) = describe_test(&v, on_mac());
                    view! {
                        <span class=if ok { "ok-text" } else { "error-text" } data-ok=ok.to_string()>
                            {icon(if ok { Glyph::CheckCircle } else { Glyph::Warning })}{text}
                        </span>
                    }.into_any()
                }
                TestState::Failed(e) => view! { <span class="error-text" data-ok="false">{e}</span> }.into_any(),
            })}
        </span>
    }
}

/// The form. `on_saved` runs after a successful save.
/// Id of the "API key required" line, which describes the key field.
const KEY_REQUIRED_ID: &str = "byok-key-required";

#[component]
pub fn ByokForm(#[prop(optional, into)] on_saved: Option<Callback<()>>) -> impl IntoView {
    let shell = Shell::get();
    let tasks = Tasks::here();
    let stored = shell
        .config
        .with_untracked(|c| c.as_ref().and_then(|c| c.extra.get("byok").cloned()))
        .unwrap_or(Value::Null);
    let s_protocol = stored["protocol"]
        .as_str()
        .unwrap_or("anthropic")
        .to_owned();
    let s_base = stored["baseUrl"].as_str().map(str::to_owned);
    let has_key = stored["hasApiKey"] == true;
    // The base URL a stored key belongs to ("" when the default host).
    let key_base = RwSignal::new(has_key.then(|| s_base.clone().unwrap_or_default()));
    let key_hint = stored["apiKeyHint"].as_str().unwrap_or_default().to_owned();
    let initial = byok::preset_for(&s_protocol, s_base.as_deref())
        .map_or("custom", |p| p.id)
        .to_owned();

    let preset_id = RwSignal::new(initial);
    let protocol = RwSignal::new(s_protocol);
    let base_url = RwSignal::new(s_base.unwrap_or_default());
    let api_key = RwSignal::new(String::new());
    let show_key = RwSignal::new(false);
    let cleaned = RwSignal::new(false);
    let model = RwSignal::new(stored["model"].as_str().unwrap_or_default().to_owned());
    let api_version = RwSignal::new(stored["apiVersion"].as_str().unwrap_or_default().to_owned());
    let azure = move || protocol.get() == "azure";
    let fetched = RwSignal::new(Vec::<String>::new());
    let fetch_state = RwSignal::new(None::<Result<usize, String>>);
    let test = RwSignal::new(None::<TestState>);
    let saved = RwSignal::new(None::<Result<(), String>>);

    let pick = move |id: String| {
        if let Some(p) = byok::preset(&id) {
            protocol.set(p.protocol.to_owned());
            base_url.set(p.base_url.to_owned());
            model.set(p.models[0].to_owned());
        }
        fetched.set(Vec::new());
        test.set(None);
        preset_id.set(id);
    };
    let suggested = move || {
        let mut list: Vec<String> = fetched.get();
        if let Some(p) = byok::preset(&preset_id.get()) {
            for m in p.models {
                if !list.iter().any(|x| x == m) {
                    list.push((*m).to_owned());
                }
            }
        }
        list
    };
    // The key is sent only when typed; otherwise the daemon uses the
    // stored one (for the stored base URL only).
    let body = move || {
        let mut b = json!({
            "protocol": protocol.get_untracked(),
            "baseUrl": base_url.get_untracked().trim(),
            "model": model.get_untracked().trim(),
        });
        let key = api_key.get_untracked();
        if !key.is_empty() {
            b["apiKey"] = json!(key);
        }
        // An emptied field clears a saved version (back to the default).
        let version = api_version.get_untracked();
        let version = version.trim();
        b["apiVersion"] = if protocol.get_untracked() == "azure" && !version.is_empty() {
            json!(version)
        } else {
            Value::Null
        };
        b
    };
    let run_test = move |_| {
        let mut b = body();
        b["mode"] = json!("provider");
        test.set(Some(TestState::Running));
        tasks.spawn(async move {
            test.set(Some(
                match api::post::<_, Value>("/api/test/connection", &b).await {
                    Ok(v) => TestState::Done(v),
                    Err(e) => TestState::Failed(api::failure(T::TestRunFailed, &e)),
                },
            ));
        });
    };
    let fetch = move |_| {
        let b = body();
        fetch_state.set(None);
        tasks.spawn(async move {
            match api::post::<_, Value>("/api/provider/models", &b).await {
                Ok(v) => {
                    let list: Vec<String> = v["models"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(|m| m.as_str().map(str::to_owned))
                                .collect()
                        })
                        .unwrap_or_default();
                    fetch_state.set(Some(Ok(list.len())));
                    fetched.set(list);
                }
                Err(e) => fetch_state.set(Some(Err(api::failure(T::ModelsFetchFailed, &e)))),
            }
        });
    };
    let key_missing = move || {
        api_key.with(|k| {
            base_url.with(|b| {
                key_base.with(|s| byok::key_missing(&preset_id.get(), k, b, s.as_deref()))
            })
        })
    };
    let save = move |_| {
        if key_missing() {
            return;
        }
        let mut byok = body();
        if byok["baseUrl"] == "" {
            byok["baseUrl"] = Value::Null;
        }
        if byok["model"] == "" {
            byok["model"] = Value::Null;
        }
        let mut next = shell.config.get_untracked().unwrap_or_default();
        let merged = match next.extra.get("byok") {
            Some(Value::Object(old)) => {
                let mut o = old.clone();
                o.remove("hasApiKey");
                o.remove("apiKeyHint");
                if let Value::Object(new) = &byok {
                    for (k, v) in new {
                        o.insert(k.clone(), v.clone());
                    }
                }
                Value::Object(o)
            }
            _ => byok,
        };
        next.extra.insert("byok".to_owned(), merged);
        next.agent_id = Some("byok".to_owned());
        let sent_key = !api_key.get_untracked().is_empty();
        let sent_base = base_url.get_untracked();
        let work = async move {
            let res = shell.save_config(next).await;
            if res.is_ok() {
                shell.reload_agents();
            }
            res
        };
        tasks.spawn_then(work, move |res| {
            if res.is_ok() {
                if sent_key {
                    key_base.set(Some(sent_base));
                }
                api_key.set(String::new());
                if let Some(cb) = on_saved {
                    cb.run(());
                }
            }
            saved.set(Some(res));
        });
    };
    let needs_key = move || byok::preset(&preset_id.get()).is_none_or(|p| p.needs_key);
    let shape_warning = move || {
        let key = api_key.get();
        !key.is_empty() && byok::key_shape_warning(&preset_id.get(), &key)
    };

    view! {
        <div class="byok-form" data-testid="byok-form">
            <div class="row wrap">
                <label class="field grow">
                    <span>{t(T::Provider)}</span>
                    <select data-testid="byok-preset" on:change=live(move |ev| pick(event_target_value(&ev)))>
                        {PRESETS.iter().map(|p| {
                            let id = p.id;
                            view! { <option value=id selected=move || preset_id.get() == id>{p.label}</option> }
                        }).collect_view()}
                        <option value="custom" selected=move || preset_id.get() == "custom">{t(T::CustomProvider)}</option>
                    </select>
                </label>
                <Show when=move || preset_id.get() == "custom">
                    <label class="field">
                        <span>{t(T::Protocol)}</span>
                        <select data-testid="byok-protocol" on:change=live(move |ev| protocol.set(event_target_value(&ev)))>
                            <option value="anthropic" selected=move || protocol.get() == "anthropic">"Anthropic Messages"</option>
                            <option value="openai" selected=move || protocol.get() == "openai">{t(T::OpenAiCompatible)}</option>
                            <option value="azure" selected=move || protocol.get() == "azure">"Azure OpenAI"</option>
                        </select>
                    </label>
                </Show>
            </div>
            <label class="field">
                <span>{t(T::BaseUrl)}</span>
                <input class="input mono" data-testid="byok-base-url"
                    placeholder=move || if azure() { "https://<resource>.openai.azure.com" } else { "https://…" }
                    prop:value=move || base_url.get()
                    on:input=live(move |ev| { base_url.set(event_target_value(&ev)); test.set(None); })/>
            </label>
            <Show when=needs_key>
                <label class="field">
                    <span>{t(T::ApiKey)}</span>
                    <span class="row key-row">
                        <input class="input mono grow" data-testid="byok-key" autocomplete="off"
                            aria-describedby=move || key_missing().then_some(KEY_REQUIRED_ID)
                            type=move || if show_key.get() { "text" } else { "password" }
                            placeholder=if has_key { tf(T::ApiKeyStored, &[&key_hint]) } else { t(T::ApiKeyPlaceholder).to_owned() }
                            prop:value=move || api_key.get()
                            on:input=live(move |ev| {
                                let (key, changed) = byok::clean_key(&event_target_value(&ev));
                                cleaned.set(changed);
                                api_key.set(key);
                            })/>
                        <button class="icon-btn" aria-label=move || if show_key.get() { t(T::HideKey) } else { t(T::ShowKey) }
                            data-tip=move || if show_key.get() { t(T::HideKey) } else { t(T::ShowKey) }
                            aria-pressed=move || show_key.get().to_string()
                            on:click=move |_| show_key.update(|s| *s = !*s)>
                            {move || icon(if show_key.get() { Glyph::EyeOff } else { Glyph::Eye })}
                        </button>
                    </span>
                    {move || key_missing().then(|| view! { <span class="muted" id=KEY_REQUIRED_ID data-testid="byok-key-required">{t(T::ApiKeyRequired)}</span> })}
                    {move || cleaned.get().then(|| view! { <span class="muted">{t(T::ApiKeyCleaned)}</span> })}
                    {move || shape_warning().then(|| view! { <span class="warning-text">{t(T::ApiKeyShape)}</span> })}
                </label>
            </Show>
            <Show when=azure>
                <label class="field">
                    <span>{t(T::ApiVersion)}</span>
                    <input class="input mono" data-testid="byok-api-version" placeholder="2024-10-21"
                        prop:value=move || api_version.get()
                        on:input=live(move |ev| { api_version.set(event_target_value(&ev)); test.set(None); })/>
                </label>
            </Show>
            <label class="field">
                <span>{move || if azure() { t(T::AzureDeployment) } else { t(T::Model) }}</span>
                <span class="row">
                    <input class="input mono grow" data-testid="byok-model" list="byok-models"
                        prop:value=move || model.get()
                        on:input=live(move |ev| model.set(event_target_value(&ev)))/>
                    <button class="btn small" data-testid="byok-fetch-models" on:click=fetch>{icon(Glyph::Refresh)}{t(T::FetchModels)}</button>
                </span>
                <datalist id="byok-models">
                    {move || suggested().into_iter().map(|m| view! { <option value=m></option> }).collect_view()}
                </datalist>
                <span class="muted" data-testid="byok-models-state">{move || match fetch_state.get() {
                    Some(Ok(n)) => tf(T::FetchedModels, &[&n.to_string()]),
                    Some(Err(e)) => e,
                    None => t(T::ModelSourceSuggested).to_owned(),
                }}</span>
            </label>
            <div class="row byok-actions">
                <button class="btn" data-testid="byok-test" on:click=run_test>{icon(Glyph::Play)}{t(T::Test)}</button>
                <TestResultLine state=test testid="byok-test-result"/>
                <span class="spacer"></span>
                {move || match saved.get() {
                    Some(Ok(())) => view! { <span class="ok-text">{icon(Glyph::Check)}{t(T::Saved)}</span> }.into_any(),
                    Some(Err(e)) => view! { <span class="error-text">{e}</span> }.into_any(),
                    None => ().into_any(),
                }}
                // Azure has no shared host: nothing to save without the endpoint.
                <button class="btn primary" data-testid="byok-save" on:click=save
                    disabled=move || key_missing() || (azure() && base_url.with(|b| b.trim().is_empty()))>{t(T::SaveProvider)}</button>
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_timeout_on_a_mac_names_the_permission_dialog() {
        let agent = json!({ "ok": false, "kind": "timeout", "latencyMs": 45_002, "agentName": "Claude Code" });
        assert_eq!(
            describe_test(&agent, true),
            (false, tf(T::TestTimeoutMac, &["45002"]))
        );
        assert_eq!(
            describe_test(&agent, false),
            (false, tf(T::TestTimeout, &["45002"]))
        );
        // An API key test has no agent and no dialog to wait on.
        let byok = json!({ "ok": false, "kind": "timeout", "latencyMs": 30_000 });
        assert_eq!(
            describe_test(&byok, true),
            (false, tf(T::TestTimeout, &["30000"]))
        );
        assert!(!agent_timed_out_on_mac(
            &json!({ "ok": false, "kind": "unknown", "agentName": "Codex" }),
            true
        ));
    }

    /// An empty account is not told to wait (#706).
    #[test]
    fn a_test_with_no_credit_left_says_so() {
        let v = json!({ "ok": false, "kind": "out_of_credit", "status": 400, "detail": "x" });
        let (ok, text) = describe_test(&v, false);
        assert!(!ok);
        assert!(text.contains("no credit left"), "{text}");
    }

    /// A passed test says only that it works: no reply time and no sample
    /// of the reply (#606).
    #[test]
    fn a_passed_test_says_it_works_and_nothing_else() {
        let agent =
            json!({ "ok": true, "latencyMs": 4_036, "sample": "ok", "agentName": "Claude Code" });
        let (ok, text) = describe_test(&agent, true);
        assert!(ok);
        assert_eq!(text, "Claude Code is ready");
        let byok = json!({ "ok": true, "latencyMs": 812, "sample": "ok" });
        let (ok, text) = describe_test(&byok, false);
        assert!(ok);
        assert_eq!(text, "Connected.");
    }
}
