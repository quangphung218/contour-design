//! Property of `PUT /api/agent-cli-env` (Settings → an agent's own base
//! URL and key): over a random run of saves against a real daemon, what is
//! stored is what each save asked, and a saved key (`*_API_KEY`) belongs to
//! the route it was saved with: a save that changes a base URL, config dir,
//! home or binary drops every key it does not send as a string, `{set:
//! true}` (the redacted echo) included. A save refused (a key the agent
//! does not take, a value of two lines, not a string) writes nothing.
//!
//! `PROPTEST_CASES` cases (32 by default: each one runs a few requests).

#![allow(clippy::unwrap_used, clippy::panic)] // tests fail loudly by design
#![cfg(unix)]

use crate::common;

use proptest::prelude::*;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

type Env = BTreeMap<String, BTreeMap<String, String>>;

/// The agents, each with routing keys and a secret, and one key it does
/// not take.
const AGENTS: [(&str, &[&str]); 2] = [
    (
        "claude",
        &[
            "CLAUDE_CONFIG_DIR",
            "ANTHROPIC_BASE_URL",
            "ANTHROPIC_API_KEY",
            "PATH",
        ],
    ),
    (
        "codex",
        &[
            "CODEX_HOME",
            "CODEX_BIN",
            "OPENAI_BASE_URL",
            "OPENAI_API_KEY",
            "PATH",
        ],
    ),
];
const TEXTS: [&str; 6] = [
    "",
    "  ",
    "http://127.0.0.1:9/a",
    " http://127.0.0.1:9/b ",
    "sk-1234",
    "a\nb",
];

#[derive(Debug, Clone)]
enum Sent {
    Null,
    Text(usize),
    /// `{set: true}`: what a GET shows for a stored secret.
    Echo,
    Number,
}

fn sent() -> impl Strategy<Value = Sent> {
    prop_oneof![
        2 => Just(Sent::Null),
        8 => (0..TEXTS.len()).prop_map(Sent::Text),
        3 => Just(Sent::Echo),
        1 => Just(Sent::Number),
    ]
}

/// For some agents, some of their keys and what each is sent.
type Save = Vec<(usize, Vec<(usize, Sent)>)>;

/// One save: for some agents, some of their keys. `PATH` is rare.
fn save() -> impl Strategy<Value = Save> {
    let keys = |a: usize| {
        let n = AGENTS[a].1.len();
        prop::collection::vec(
            (prop_oneof![20 => 0..n - 1, 1 => Just(n - 1)], sent()),
            0..4,
        )
    };
    prop::collection::vec(
        (0..AGENTS.len()).prop_flat_map(move |a| (Just(a), keys(a))),
        1..3,
    )
}

fn body(save: &[(usize, Vec<(usize, Sent)>)]) -> Value {
    let mut env = Map::new();
    for (a, keys) in save {
        let (agent, names) = AGENTS[*a];
        let mut vars = Map::new();
        for (k, s) in keys {
            let v = match s {
                Sent::Null => Value::Null,
                Sent::Text(t) => TEXTS[*t].into(),
                Sent::Echo => json!({"set": true}),
                Sent::Number => json!(1),
            };
            vars.insert(names[*k].to_owned(), v);
        }
        env.insert(agent.to_owned(), Value::Object(vars));
    }
    json!({ "env": env })
}

fn routing(key: &str) -> bool {
    key.ends_with("_BASE_URL") || matches!(key, "CLAUDE_CONFIG_DIR" | "CODEX_HOME" | "CODEX_BIN")
}

/// What the save should store over `before`, `None` when it is refused.
fn model(before: &Env, body: &Value) -> Option<Env> {
    let mut env = before.clone();
    for (agent, vars) in body["env"].as_object().unwrap() {
        let vars = vars.as_object().unwrap();
        let stored = env.entry(agent.clone()).or_default();
        let routes = |m: &BTreeMap<String, String>| {
            m.iter()
                .filter(|(k, _)| routing(k))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect::<Vec<_>>()
        };
        let route_before = routes(stored);
        for (key, value) in vars {
            if key == "PATH" {
                return None;
            }
            match value {
                Value::Null => {
                    stored.remove(key);
                }
                Value::String(s) if s.trim().is_empty() => {
                    stored.remove(key);
                }
                Value::String(s) if s.contains('\n') => return None,
                Value::String(s) => {
                    stored.insert(key.clone(), s.trim().to_owned());
                }
                Value::Object(_) => {}
                _ => return None,
            }
        }
        if routes(stored) != route_before {
            // A key goes only where it was saved for, unless sent anew.
            stored.retain(|k, _| {
                !k.ends_with("_API_KEY") || vars.get(k).is_some_and(Value::is_string)
            });
        }
        if stored.is_empty() {
            env.remove(agent);
        }
    }
    Some(env)
}

fn stored(d: &common::Daemon) -> Env {
    std::fs::read(d.data.join("agent-cli-env.json"))
        .ok()
        .map(|b| serde_json::from_slice(&b).unwrap())
        .unwrap_or_default()
}

async fn check(d: &common::Daemon, saves: &[Save]) -> Result<(), TestCaseError> {
    match std::fs::remove_file(d.data.join("agent-cli-env.json")) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => panic!("{e}"),
        _ => {}
    }
    for (i, save) in saves.iter().enumerate() {
        let before = stored(d);
        let body = body(save);
        let res = d
            .http
            .put(format!("{}/api/agent-cli-env", d.base))
            .json(&body)
            .send()
            .await
            .unwrap();
        let status = res.status();
        let now = stored(d);
        let at = format!("save {i}: {body}\nbefore {before:?}");
        match model(&before, &body) {
            Some(expected) => {
                prop_assert!(status.is_success(), "{}: {}", at, status);
                prop_assert_eq!(now, expected, "{}", at);
            }
            None => {
                prop_assert_eq!(status.as_u16(), 400, "{}", at);
                prop_assert_eq!(now, before, "{}: refused, yet written", at);
            }
        }
    }
    Ok(())
}

#[test]
fn a_saved_agent_key_stays_only_on_its_route() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let d = rt.block_on(common::daemon());
    let config = od_testkit::config_cases(32);
    let mut runner = proptest::test_runner::TestRunner::new(config);
    let result = runner.run(&prop::collection::vec(save(), 1..8), |saves| {
        rt.block_on(check(&d, &saves))
    });
    if let Err(e) = result {
        panic!("{e}");
    }
}
