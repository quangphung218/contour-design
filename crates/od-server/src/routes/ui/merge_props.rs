//! Properties of `PUT /api/app-config`'s merge (`merge_patch`, RFC 7396,
//! QA-108) and of the BYOK key and model that go with their route:
//!
//! - a patch that is the RFC 7396 diff of two configs turns the first into
//!   the second;
//! - a patch that sends only some of the leaves that changed leaves every
//!   other leaf as it was;
//! - the stored `byok.apiKey` stays only while the merged `byok` keeps the
//!   protocol and base URL it was saved with (unless the patch sends a key);
//!   the model likewise, unless `savedRoute` says the window moved the route
//!   itself; `savedRoute` is never stored.
//!
//! `PROPTEST_CASES` cases (256 by default; the cases are pure).

use super::{API_KEY, BYOK_KEY, MODEL, SAVED_ROUTE, merge_patch, validate_patch};
use proptest::prelude::*;
use serde_json::{Map, Value, json};

const KEYS: [&str; 4] = ["a", "b", "c", "d"];

/// A value that is no object: what a leaf holds.
fn scalar() -> impl Strategy<Value = Value> {
    prop_oneof![
        any::<bool>().prop_map(Value::Bool),
        (0..3_i64).prop_map(Value::from),
        prop::sample::select(vec!["x", "y", ""]).prop_map(Value::from),
        prop::collection::vec((0..3_i64).prop_map(Value::from), 0..3).prop_map(Value::Array),
    ]
}

/// A config: objects up to three deep over a few keys, so two configs
/// share most paths. No `null` (RFC 7396 cannot store one) and no `byok`
/// (its key and model follow rules of their own, checked below).
fn config() -> impl Strategy<Value = Map<String, Value>> {
    let value = scalar().prop_recursive(3, 24, 4, |inner| {
        prop::collection::btree_map(prop::sample::select(KEYS.to_vec()), inner, 0..4)
            .prop_map(|m| Value::Object(m.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()))
    });
    prop::collection::btree_map(prop::sample::select(KEYS.to_vec()), value, 0..4)
        .prop_map(|m| m.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

/// The RFC 7396 patch that turns `from` into `to`: a key gone is `null`,
/// an object over an object is the patch between them, anything else
/// changed is its new value; nothing for what did not change.
fn diff(from: &Map<String, Value>, to: &Map<String, Value>) -> Map<String, Value> {
    let mut patch = Map::new();
    for key in from.keys().filter(|k| !to.contains_key(*k)) {
        patch.insert(key.clone(), Value::Null);
    }
    for (key, new) in to {
        match (from.get(key), new) {
            (Some(old), new) if old == new => {}
            (Some(Value::Object(old)), Value::Object(new)) => {
                patch.insert(key.clone(), Value::Object(diff(old, new)));
            }
            _ => {
                patch.insert(key.clone(), new.clone());
            }
        }
    }
    patch
}

/// `patch` with only the entries `keep` picks (in its order, depth first),
/// at any depth: an object kept may lose some of its own entries.
fn some_of(
    patch: &Map<String, Value>,
    keep: &mut impl Iterator<Item = bool>,
) -> Map<String, Value> {
    let mut out = Map::new();
    for (key, value) in patch {
        if !keep.next().unwrap_or(true) {
            continue;
        }
        let value = match value {
            Value::Object(inner) => Value::Object(some_of(inner, keep)),
            other => other.clone(),
        };
        out.insert(key.clone(), value);
    }
    out
}

/// Every leaf of `config` by its path: a value that is no object, or an
/// empty object.
fn leaves(config: &Map<String, Value>) -> Vec<(Vec<String>, Value)> {
    fn walk(at: &mut Vec<String>, v: &Value, out: &mut Vec<(Vec<String>, Value)>) {
        match v {
            Value::Object(m) if !m.is_empty() => {
                for (k, inner) in m {
                    at.push(k.clone());
                    walk(at, inner, out);
                    at.pop();
                }
            }
            leaf => out.push((at.clone(), leaf.clone())),
        }
    }
    let mut out = Vec::new();
    walk(&mut Vec::new(), &Value::Object(config.clone()), &mut out);
    out
}

/// Whether `patch` names the leaf at `path` or something above it with
/// anything but an object to merge into (that one is replaced or removed),
/// or names the leaf itself (an object merged into a leaf replaces it).
fn touches(patch: &Map<String, Value>, path: &[String]) -> bool {
    let mut at = patch;
    for (i, key) in path.iter().enumerate() {
        match at.get(key) {
            None => return false,
            Some(Value::Object(inner)) if i + 1 < path.len() => at = inner,
            Some(_) => return true,
        }
    }
    // An empty path is the config itself: every patch touches it.
    true
}

fn at_path<'a>(config: &'a Map<String, Value>, path: &[String]) -> Option<&'a Value> {
    let (last, above) = path.split_last()?;
    let mut at = config;
    for key in above {
        at = at.get(key)?.as_object()?;
    }
    at.get(last)
}

fn merged(config: &Map<String, Value>, patch: &Map<String, Value>) -> Map<String, Value> {
    let mut out = config.clone();
    merge_patch(&mut out, patch.clone());
    out
}

proptest! {
    #![proptest_config(od_testkit::config())]

    /// `merge_patch(c, diff(c, c')) == c'`.
    #[test]
    fn the_diff_of_two_configs_merges_one_into_the_other(c in config(), next in config()) {
        let patch = diff(&c, &next);
        prop_assert_eq!(merged(&c, &patch), next, "patch {}", Value::Object(patch.clone()));
    }

    /// A window that sends only some of the leaves it changed keeps every
    /// other leaf another window saved (QA-108), and the leaves it sent
    /// land.
    #[test]
    fn a_patch_of_some_changed_leaves_keeps_every_other_leaf(
        c in config(),
        next in config(),
        keep in prop::collection::vec(any::<bool>(), 32),
    ) {
        let patch = some_of(&diff(&c, &next), &mut keep.into_iter());
        let out = merged(&c, &patch);
        let shown = || format!("patch {}\nout {}", Value::Object(patch.clone()), Value::Object(out.clone()));
        for (path, before) in leaves(&c) {
            if !touches(&patch, &path) {
                prop_assert_eq!(at_path(&out, &path), Some(&before), "{:?} lost\n{}", path, shown());
            }
        }
        for (path, sent) in leaves(&patch) {
            // An empty object sent merges into what is there; `null` removes.
            if sent.is_null() {
                prop_assert_eq!(at_path(&out, &path), None, "{:?} not removed\n{}", path, shown());
            } else if sent != json!({}) {
                prop_assert_eq!(at_path(&out, &path), Some(&sent), "{:?} not set\n{}", path, shown());
            }
        }
    }
}

// --- BYOK ---------------------------------------------------------------

/// Base URLs by the endpoint they name (`same_base`): each class is one
/// endpoint, its spellings what a user may type. `None` is no `baseUrl`.
const BASES: [&[Option<&str>]; 4] = [
    // The protocol's own host.
    &[None, Some(""), Some("  ")],
    &[
        Some("https://a.example/v1"),
        Some("https://a.example/v1/"),
        Some("a.example/v1"),
        Some(" https://a.example/v1 "),
    ],
    &[Some("https://b.example/v1")],
    &[Some("http://a.example/v1")],
];

/// Protocols by where they send a key: `openai-compatible` is `openai`.
const PROTOCOLS: [(&str, usize); 4] = [
    ("openai", 0),
    ("openai-compatible", 0),
    ("anthropic", 1),
    ("azure", 2),
];

/// A route: protocol class (`None`: no protocol) and base class.
type Route = (Option<usize>, usize);

/// A `byok` field a patch may send: left out, `null`, or a value.
#[derive(Debug, Clone)]
enum Field<T> {
    Out,
    Null,
    Set(T),
}

fn field<T: std::fmt::Debug + Clone + 'static>(
    value: impl Strategy<Value = T> + 'static,
) -> impl Strategy<Value = Field<T>> {
    prop_oneof![
        2 => Just(Field::Out),
        1 => Just(Field::Null),
        2 => value.prop_map(Field::Set),
    ]
}

/// A protocol (index into [`PROTOCOLS`]) and a base (class, spelling).
fn route() -> impl Strategy<Value = (Option<usize>, (usize, usize))> {
    (
        prop::option::weighted(0.9, 0..PROTOCOLS.len()),
        (0..BASES.len()).prop_flat_map(|c| (Just(c), 0..BASES[c].len())),
    )
}

fn insert_route(
    byok: &mut Map<String, Value>,
    (protocol, (class, spelling)): (Option<usize>, (usize, usize)),
) {
    if let Some(p) = protocol {
        byok.insert("protocol".into(), PROTOCOLS[p].0.into());
    }
    if let Some(base) = BASES[class][spelling] {
        byok.insert("baseUrl".into(), base.into());
    }
}

/// The route a stored `byok` sends its key to.
fn route_of((protocol, (class, _)): (Option<usize>, (usize, usize))) -> Route {
    (protocol.map(|p| PROTOCOLS[p].1), class)
}

#[derive(Debug, Clone)]
struct Stored {
    route: (Option<usize>, (usize, usize)),
    key: Option<&'static str>,
    model: Option<&'static str>,
    api_version: bool,
}

#[derive(Debug, Clone)]
struct Patch {
    protocol: Field<usize>,
    base: Field<(usize, usize)>,
    key: Field<&'static str>,
    model: Field<&'static str>,
    api_version: Field<&'static str>,
    saved_route: Option<(Option<usize>, (usize, usize))>,
}

fn stored() -> impl Strategy<Value = Option<Stored>> {
    let one = (
        route(),
        prop::option::of(prop::sample::select(vec!["sk-old"])),
        prop::option::of(prop::sample::select(vec!["m-old"])),
        any::<bool>(),
    )
        .prop_map(|(route, key, model, api_version)| Stored {
            route,
            key,
            model,
            api_version,
        });
    prop::option::weighted(0.9, one)
}

fn patch() -> impl Strategy<Value = Patch> {
    (
        field(0..PROTOCOLS.len()),
        field((0..BASES.len()).prop_flat_map(|c| (Just(c), 0..BASES[c].len()))),
        field(prop::sample::select(vec!["sk-new"])),
        field(prop::sample::select(vec!["m-new"])),
        field(prop::sample::select(vec!["2024-01"])),
        prop::option::of(route()),
    )
        .prop_map(
            |(protocol, base, key, model, api_version, saved_route)| Patch {
                protocol,
                base,
                key,
                model,
                api_version,
                saved_route,
            },
        )
}

fn put<T>(byok: &mut Map<String, Value>, name: &str, f: &Field<T>, to: impl Fn(&T) -> Value) {
    match f {
        Field::Out => {}
        Field::Null => {
            byok.insert(name.into(), Value::Null);
        }
        Field::Set(v) => {
            byok.insert(name.into(), to(v));
        }
    }
}

fn stored_json(s: &Stored) -> Value {
    let mut byok = Map::new();
    insert_route(&mut byok, s.route);
    if let Some(k) = s.key {
        byok.insert(API_KEY.into(), k.into());
    }
    if let Some(m) = s.model {
        byok.insert(MODEL.into(), m.into());
    }
    if s.api_version {
        byok.insert("apiVersion".into(), "2023-05".into());
    }
    Value::Object(byok)
}

fn patch_json(p: &Patch) -> Map<String, Value> {
    let mut byok = Map::new();
    put(&mut byok, "protocol", &p.protocol, |i| {
        PROTOCOLS[*i].0.into()
    });
    put(&mut byok, "baseUrl", &p.base, |(c, s)| {
        BASES[*c][*s].map_or(Value::Null, Value::from)
    });
    put(&mut byok, API_KEY, &p.key, |k| (*k).into());
    put(&mut byok, MODEL, &p.model, |m| (*m).into());
    put(&mut byok, "apiVersion", &p.api_version, |v| (*v).into());
    if let Some(seen) = p.saved_route {
        let mut r = Map::new();
        insert_route(&mut r, seen);
        byok.insert(SAVED_ROUTE.into(), Value::Object(r));
    }
    let mut patch = Map::new();
    patch.insert(BYOK_KEY.into(), Value::Object(byok));
    patch
}

/// What a field ends as: the patch's, else what was stored.
fn ends<T: Copy>(sent: &Field<T>, before: Option<T>) -> Option<T> {
    match sent {
        Field::Out => before,
        Field::Null => None,
        Field::Set(v) => Some(*v),
    }
}

proptest! {
    #![proptest_config(od_testkit::config())]

    /// The stored key and model go only where they were saved for.
    #[test]
    fn the_byok_key_and_model_stay_only_on_their_route(
        before in stored(),
        p in patch(),
        theme in any::<bool>(),
    ) {
        let mut config = Map::new();
        if let Some(s) = &before {
            config.insert(BYOK_KEY.into(), stored_json(s));
        }
        let mut patch = patch_json(&p);
        if theme {
            patch.insert("theme".into(), "dark".into());
        }
        // `PUT /api/app-config` takes only a patch that passes.
        prop_assume!(validate_patch(&patch).is_ok());
        let out = merged(&config, &patch);
        let byok = out.get(BYOK_KEY).and_then(Value::as_object).cloned().unwrap_or_default();
        let shown = || format!("stored {:?}\npatch {}\nout {}", before.as_ref().map(stored_json), Value::Object(patch.clone()), Value::Object(out.clone()));

        // The route after the merge: a patch that names the protocol sets
        // the whole route (a base it leaves out is the protocol's own).
        let protocol_before = before.as_ref().and_then(|s| s.route.0);
        let base_before = before.as_ref().map_or(0, |s| (s.route.1).0);
        let route_after: Route = match p.protocol {
            Field::Set(i) => (Some(PROTOCOLS[i].1), ends(&p.base, None).map_or(0, |(c, _)| c)),
            _ => (
                ends(&p.protocol, protocol_before).map(|i| PROTOCOLS[i].1),
                match p.base {
                    Field::Out => base_before,
                    Field::Null => 0,
                    Field::Set((c, _)) => c,
                },
            ),
        };
        let route_before = before.as_ref().map(|s| route_of(s.route));
        let moved = route_before != Some(route_after);

        let key = match p.key {
            Field::Out if moved => None,
            _ => ends(&p.key, before.as_ref().and_then(|s| s.key)),
        };
        prop_assert_eq!(byok.get(API_KEY).and_then(Value::as_str), key, "key\n{}", shown());

        // A window that saw the stored route and moved it keeps the model.
        let saw_it = p.saved_route.map(route_of) == route_before && route_before.is_some();
        let model = match p.model {
            Field::Out if moved && !saw_it => None,
            _ => ends(&p.model, before.as_ref().and_then(|s| s.model)),
        };
        prop_assert_eq!(byok.get(MODEL).and_then(Value::as_str), model, "model\n{}", shown());

        prop_assert!(!byok.contains_key(SAVED_ROUTE), "savedRoute stored\n{}", shown());
        if theme {
            prop_assert_eq!(out.get("theme"), Some(&json!("dark")));
        }
    }

    /// A `byok: null` removes the provider, key and all; a patch without
    /// `byok` leaves it as it was.
    #[test]
    fn a_patch_without_byok_keeps_it_and_null_removes_it(before in stored(), remove in any::<bool>()) {
        let mut config = Map::new();
        if let Some(s) = &before {
            config.insert(BYOK_KEY.into(), stored_json(s));
        }
        let mut patch = Map::new();
        patch.insert("theme".into(), "dark".into());
        if remove {
            patch.insert(BYOK_KEY.into(), Value::Null);
        }
        let out = merged(&config, &patch);
        let expected = if remove { None } else { config.get(BYOK_KEY) };
        prop_assert_eq!(out.get(BYOK_KEY), expected);
    }
}
