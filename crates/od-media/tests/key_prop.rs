//! Property of `PUT /api/media/config` (`od_media::ConfigFile::write`):
//! over a random run of saves, what is stored is what the request asked,
//! and a key the request keeps without seeing it (`apiKey: ""` with
//! `preserveApiKey: true`, the form holds only the masked tail) stays only
//! while the base URL is the one it was saved with. A save replaces the
//! whole map (a provider left out is gone), keeps no empty entry, and
//! writes nothing when it is refused (unknown provider, a base URL that is
//! not http(s)).
//!
//! `PROPTEST_CASES` cases (64 by default).

#![allow(clippy::unwrap_used, clippy::panic)] // a test fails loudly by design

use od_media::ConfigFile;
use od_media::config::{ProviderEntry, StoredConfig};
use proptest::prelude::*;
use serde_json::{Map, Value, json};

const PROVIDERS: [&str; 3] = ["openai", "fal", "not-a-provider"];
const KEYS: [&str; 5] = ["", "  ", "sk-one-1111", "sk-two-2222", " sk-three-3333 "];
/// Base URLs; those that differ only by a last `/` (or spaces around) name
/// one endpoint.
const BASES: [&str; 6] = [
    "",
    "https://a.example/v1",
    "https://a.example/v1/",
    " https://a.example/v1 ",
    "https://b.example/v1",
    "ftp://a.example/v1",
];
const MODELS: [&str; 3] = ["", "m1", " m2 "];

#[derive(Debug, Clone)]
struct Entry {
    key: usize,
    preserve: Option<bool>,
    base: usize,
    model: usize,
}

fn entry() -> impl Strategy<Value = Entry> {
    (
        0..KEYS.len(),
        prop::option::of(prop::bool::weighted(0.8)),
        0..BASES.len(),
        0..MODELS.len(),
    )
        .prop_map(|(key, preserve, base, model)| Entry {
            key,
            preserve,
            base,
            model,
        })
}

/// One save: an entry for some providers; mostly known ones.
fn save() -> impl Strategy<Value = Vec<(usize, Entry)>> {
    prop::collection::vec(
        (
            prop_oneof![10 => 0..2_usize, 1 => Just(2_usize)],
            entry(),
        ),
        0..3,
    )
}

fn body(save: &[(usize, Entry)]) -> Value {
    let mut providers = Map::new();
    for (p, e) in save {
        let mut v = json!({
            "apiKey": KEYS[e.key],
            "baseUrl": BASES[e.base],
            "model": MODELS[e.model],
        });
        if let Some(keep) = e.preserve {
            v["preserveApiKey"] = Value::Bool(keep);
        }
        providers.insert(PROVIDERS[*p].to_owned(), v);
    }
    json!({ "providers": providers })
}

/// What the save should store over `before`, `None` when it is refused.
fn model(before: &StoredConfig, save: &[(usize, Entry)]) -> Option<StoredConfig> {
    // A later entry for one provider replaces the earlier one (a JSON object).
    let mut asked = std::collections::BTreeMap::new();
    for (p, e) in save {
        asked.insert(PROVIDERS[*p], e.clone());
    }
    let mut next = StoredConfig::default();
    for (id, e) in asked {
        let base = BASES[e.base].trim();
        if id == "not-a-provider" || !(base.is_empty() || base.starts_with("http")) {
            return None;
        }
        let mut key = KEYS[e.key].trim().to_owned();
        if key.is_empty() && e.preserve == Some(true) {
            // The stored key, only on the endpoint it was saved with.
            let endpoint = |b: &str| b.trim_end_matches('/').to_owned();
            key = before
                .providers
                .get(id)
                .filter(|p| endpoint(&p.base_url) == endpoint(base))
                .map(|p| p.api_key.clone())
                .unwrap_or_default();
        }
        let model = Some(MODELS[e.model].trim().to_owned()).filter(|m| !m.is_empty());
        if key.is_empty() && base.is_empty() && model.is_none() {
            continue;
        }
        next.providers.insert(
            id.to_owned(),
            ProviderEntry {
                api_key: key,
                base_url: base.to_owned(),
                model,
            },
        );
    }
    Some(next)
}

fn check(saves: &[Vec<(usize, Entry)>]) -> Result<(), TestCaseError> {
    let tmp = tempfile::tempdir().unwrap();
    let file = ConfigFile::in_dir(tmp.path());
    for (i, save) in saves.iter().enumerate() {
        let before = file.read();
        let body = body(save);
        let done = file.write(&body);
        let now = file.read();
        let at = format!("save {i}: {body}\nbefore {before:?}");
        match model(&before, save) {
            Some(expected) => {
                prop_assert!(done.is_ok(), "{}: {:?}", at, done);
                prop_assert_eq!(now, expected, "{}", at);
            }
            None => {
                prop_assert!(done.is_err(), "{}: should be refused", at);
                prop_assert_eq!(now, before, "{}: refused, yet written", at);
            }
        }
    }
    Ok(())
}

#[test]
fn a_kept_key_stays_only_on_the_base_url_it_was_saved_with() {
    let config = od_testkit::config_cases(64);
    let mut runner = proptest::test_runner::TestRunner::new(config);
    let result = runner.run(&prop::collection::vec(save(), 1..12), |saves| {
        check(&saves)
    });
    if let Err(e) = result {
        panic!("{e}");
    }
}
