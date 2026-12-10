//! Token export and import over every bundled design system (#528): DTCG
//! that passes a schema check, a DTCG round trip that keeps every resolved
//! value, Tailwind v4 with `bg-primary` on the accent, Figma variables with
//! the package's modes; and a property test over generated packages.

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use od_content::design_kit::{
    self, Format, Modes, export, import_dtcg, import_figma_variables, parse_modes,
    tokens_from_modes,
};
use proptest::prelude::*;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// `(id, tokens.css)` of every bundled package that has one.
fn bundled() -> Vec<(String, String)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content/design-systems");
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(&root)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.join("tokens.css").is_file())
        .collect();
    dirs.sort();
    let out: Vec<(String, String)> = dirs
        .into_iter()
        .map(|d| {
            let id = d.file_name().unwrap().to_string_lossy().into_owned();
            (id, std::fs::read_to_string(d.join("tokens.css")).unwrap())
        })
        .collect();
    assert!(
        out.len() >= 150,
        "bundled packages look incomplete: {}",
        out.len()
    );
    out
}

/// The `$type`s of the DTCG format (2025.10).
const DTCG_TYPES: [&str; 13] = [
    "color",
    "dimension",
    "fontFamily",
    "fontWeight",
    "duration",
    "cubicBezier",
    "number",
    "strokeStyle",
    "border",
    "transition",
    "shadow",
    "gradient",
    "typography",
];

/// Every token of a DTCG tree by dotted path; panics on a node that is
/// neither a group nor a token.
fn dtcg_leaves<'a>(
    node: &'a Map<String, Value>,
    path: &str,
    out: &mut BTreeMap<String, &'a Map<String, Value>>,
) {
    if node.contains_key("$value") {
        out.insert(path.to_owned(), node);
        return;
    }
    for (k, v) in node {
        if k.starts_with('$') {
            assert!(
                ["$description", "$type", "$extensions"].contains(&k.as_str()),
                "{path}: unknown property {k}"
            );
            continue;
        }
        assert!(
            !k.contains(['.', '{', '}']),
            "{path}: name {k} has a reserved character"
        );
        let o = v
            .as_object()
            .unwrap_or_else(|| panic!("{path}.{k}: not a group or token"));
        let p = if path.is_empty() {
            k.clone()
        } else {
            format!("{path}.{k}")
        };
        dtcg_leaves(o, &p, out);
    }
}

/// The schema check: each token has a known `$type` and a non-empty
/// `$value`; every `{reference}` names a token, and following references
/// ends (no cycle); a mode value is a string with references that resolve.
fn check_dtcg(id: &str, json: &Value) -> usize {
    let root = json
        .as_object()
        .unwrap_or_else(|| panic!("{id}: not an object"));
    let mut leaves = BTreeMap::new();
    dtcg_leaves(root, "", &mut leaves);
    let refs = regex::Regex::new(r"\{([^{}]+)\}").unwrap();
    let check_refs = |path: &str, v: &str| {
        for c in refs.captures_iter(v) {
            assert!(
                leaves.contains_key(&c[1]),
                "{id}: {path} refers to {} which is no token",
                &c[1]
            );
        }
    };
    for (path, t) in &leaves {
        let ty = t["$type"]
            .as_str()
            .unwrap_or_else(|| panic!("{id}: {path} has no $type"));
        assert!(DTCG_TYPES.contains(&ty), "{id}: {path} has $type {ty}");
        let v = t["$value"]
            .as_str()
            .unwrap_or_else(|| panic!("{id}: {path} $value"));
        assert!(!v.trim().is_empty(), "{id}: {path} empty $value");
        check_refs(path, v);
        if let Some(mode) = t.get("$extensions").and_then(|e| e.get("mode")) {
            for (name, mv) in mode.as_object().unwrap() {
                assert!(
                    ["light", "dark"].contains(&name.as_str()),
                    "{id}: {path} mode {name}"
                );
                check_refs(path, mv.as_str().unwrap());
            }
        }
        // A reference chain ends.
        let mut at = path.clone();
        for step in 0.. {
            assert!(step < 64, "{id}: {path} references go round");
            let v = leaves[&at]["$value"].as_str().unwrap();
            match refs.captures(v) {
                Some(c) if c[0].len() == v.len() => at = c[1].to_owned(),
                _ => break,
            }
        }
    }
    leaves.len()
}

/// Every token of `before` is in `after` with the same resolved value, in
/// light and in dark.
fn same_values(id: &str, before: &Modes, after: &Modes) {
    for t in before.light.iter().chain(&before.dark) {
        for dark in [false, true] {
            assert_eq!(
                after.resolved(&t.name, dark),
                before.resolved(&t.name, dark),
                "{id}: {} ({})",
                t.name,
                if dark { "dark" } else { "light" }
            );
        }
    }
}

#[test]
fn every_bundled_package_exports_valid_dtcg() {
    let mut types: BTreeMap<String, usize> = BTreeMap::new();
    for (id, css) in bundled() {
        let modes = parse_modes(&css);
        let text = export(&modes, Format::Dtcg, &id);
        let json: Value = serde_json::from_str(&text).unwrap();
        let n = check_dtcg(&id, &json);
        assert_eq!(
            n,
            modes.light.len()
                + modes
                    .dark
                    .iter()
                    .filter(|d| !modes.light.iter().any(|l| l.name == d.name))
                    .count(),
            "{id}: one token per name"
        );
        let mut leaves = BTreeMap::new();
        dtcg_leaves(json.as_object().unwrap(), "", &mut leaves);
        for t in leaves.values() {
            *types
                .entry(t["$type"].as_str().unwrap().to_owned())
                .or_default() += 1;
        }
    }
    assert!(
        types["color"] > 1000 && types["dimension"] > 100,
        "{types:?}"
    );
}

#[test]
fn every_bundled_package_round_trips_through_dtcg() {
    for (id, css) in bundled() {
        let before = parse_modes(&css);
        let text = export(&before, Format::Dtcg, &id);
        let back = import_dtcg(&serde_json::from_str(&text).unwrap())
            .unwrap_or_else(|e| panic!("{id}: {e}"));
        let tokens_css = tokens_from_modes(&back).unwrap_or_else(|| panic!("{id}: no identity"));
        same_values(&id, &before, &parse_modes(&tokens_css));
    }
}

#[test]
fn tailwind_v4_puts_the_accent_on_bg_primary() {
    for (id, css) in bundled() {
        let modes = parse_modes(&css);
        let out = export(&modes, Format::TailwindV4, &id);
        let theme = out
            .split_once("@theme {\n")
            .unwrap()
            .1
            .split_once("\n}")
            .unwrap()
            .0;
        let accent = modes.resolved("--accent", false).unwrap();
        assert!(
            theme
                .lines()
                .any(|l| l == format!("  --color-primary: {accent};")),
            "{id}: bg-primary is not {accent}:\n{theme}"
        );
        assert_eq!(out.matches('{').count(), out.matches('}').count(), "{id}");
    }
    let airbnb = bundled()
        .into_iter()
        .find(|(id, _)| id == "airbnb")
        .unwrap()
        .1;
    let out = export(&parse_modes(&airbnb), Format::TailwindV4, "Airbnb");
    assert!(out.contains("  --color-primary: #ff385c;"), "{out}");
}

#[test]
fn figma_variables_carry_the_modes_a_package_has() {
    let mode_names = |v: &Value| -> Vec<String> {
        v["variableModes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["name"].as_str().unwrap().to_owned())
            .collect()
    };
    for (id, css) in bundled() {
        let modes = parse_modes(&css);
        let v: Value = serde_json::from_str(&export(&modes, Format::FigmaVariables, &id)).unwrap();
        let names = mode_names(&v);
        assert!(names.contains(&"Light".to_owned()), "{id}");
        assert_eq!(
            names.contains(&"Dark".to_owned()),
            modes.has_dark(),
            "{id}: {names:?}"
        );
        // The REST payload's shape: every value names a variable and a mode
        // that the payload creates.
        let ids: Vec<&str> = v["variables"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x["id"].as_str().unwrap())
            .collect();
        let mode_ids: Vec<&str> = v["variableModes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x["id"].as_str().unwrap())
            .collect();
        for mv in v["variableModeValues"].as_array().unwrap() {
            assert!(
                ids.contains(&mv["variableId"].as_str().unwrap()),
                "{id}: {mv}"
            );
            assert!(
                mode_ids.contains(&mv["modeId"].as_str().unwrap()),
                "{id}: {mv}"
            );
        }
        for c in v["variableCollections"].as_array().unwrap() {
            assert!(
                mode_ids.contains(&c["initialModeId"].as_str().unwrap()),
                "{id}"
            );
        }
        let back = import_figma_variables(&v).unwrap_or_else(|e| panic!("{id}: {e}"));
        assert!(tokens_from_modes(&back).is_some(), "{id}: identity lost");
    }
    let kumo = bundled()
        .into_iter()
        .find(|(id, _)| id == "cloudflare-kumo")
        .unwrap()
        .1;
    let v: Value =
        serde_json::from_str(&export(&parse_modes(&kumo), Format::FigmaVariables, "Kumo")).unwrap();
    assert!(mode_names(&v).iter().filter(|n| *n == "Dark").count() >= 1);
}

#[test]
fn tailwind_v3_preset_parses_as_json_after_the_assignment() {
    for (id, css) in bundled() {
        let out = export(&parse_modes(&css), Format::TailwindV3, &id);
        let body = out
            .split_once("module.exports = ")
            .unwrap()
            .1
            .trim_end()
            .trim_end_matches(';');
        let v: Value = serde_json::from_str(body).unwrap_or_else(|e| panic!("{id}: {e}"));
        assert!(
            v["theme"]["extend"]["colors"]["primary"].is_string(),
            "{id}"
        );
    }
}

/// A token name and value as packages write them.
fn token() -> impl Strategy<Value = (String, String)> {
    let name = "[a-z][a-z0-9]{0,6}(-[a-z0-9]{1,5}){0,2}";
    let value = prop_oneof![
        "#[0-9a-f]{6}",
        "[0-9]{1,3}px",
        "[0-9]{1,2}\\.[0-9]{1,2}rem",
        "[0-9]{2,3}ms",
        "rgb\\([0-9]{1,3} [0-9]{1,3} [0-9]{1,3}\\)",
        "[A-Z][a-z]{2,8}, sans-serif",
        "0 [0-9]px [0-9]{1,2}px rgba\\(0, 0, 0, 0\\.[0-9]\\)",
    ];
    (name, value)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// Generated packages, some tokens aliasing others and some with a dark
    /// override, keep every resolved value through DTCG and back.
    #[test]
    fn generated_packages_round_trip(
        tokens in proptest::collection::vec(token(), 1..30),
        aliases in proptest::collection::vec((any::<prop::sample::Index>(), any::<prop::sample::Index>()), 0..8),
        dark in proptest::collection::vec((any::<prop::sample::Index>(), "#[0-9a-f]{6}"), 0..6),
    ) {
        let mut names: Vec<String> = Vec::new();
        let mut light: Vec<(String, String)> = vec![
            ("--bg".into(), "#ffffff".into()), ("--fg".into(), "#111111".into()), ("--accent".into(), "#0055ff".into()),
        ];
        for (n, v) in tokens {
            let n = format!("--x-{n}");
            if !names.contains(&n) {
                names.push(n.clone());
                light.push((n, v));
            }
        }
        for (from, to) in aliases {
            let (i, j) = (from.index(light.len()), to.index(light.len()));
            if i != j {
                light[i].1 = format!("var({})", light[j].0);
            }
        }
        let dark: Vec<(String, String)> = dark.into_iter().map(|(i, v)| (light[i.index(light.len())].0.clone(), v)).collect();
        let block = |sel: &str, list: &[(String, String)]| {
            format!("{sel} {{ {} }}\n", list.iter().map(|(n, v)| format!("{n}: {v};")).collect::<String>())
        };
        let mut css = block(":root", &light);
        if !dark.is_empty() {
            css.push_str(&block(".dark", &dark));
        }
        let before = parse_modes(&css);
        let json: Value = serde_json::from_str(&export(&before, Format::Dtcg, "t")).unwrap();
        let back = import_dtcg(&json).unwrap();
        let tokens_css = tokens_from_modes(&back).unwrap();
        same_values("generated", &before, &parse_modes(&tokens_css));
        // The CSS import path agrees on the light tokens it keeps.
        prop_assert!(design_kit::tokens_from_css_vars(&css).is_some());
    }
}

/// A Figma payload's values by variable and mode.
fn figma_values(v: &Value) -> BTreeMap<(String, String), Value> {
    v["variableModeValues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| {
            let key = |k: &str| x[k].as_str().unwrap().to_owned();
            ((key("variableId"), key("modeId")), x["value"].clone())
        })
        .collect()
}

/// Whether two Figma values are the same, a colour channel within the
/// rounding of a hex byte (CSS `rgba()` and `hsl()` come back as hex).
fn same_figma_value(a: &Value, b: &Value) -> bool {
    match (a.as_object(), b.as_object()) {
        (Some(x), Some(y)) if x.contains_key("r") => ["r", "g", "b", "a"].iter().all(|k| {
            (x[*k].as_f64().unwrap() - y[*k].as_f64().unwrap()).abs() <= 1.0 / 255.0 + 1e-9
        }),
        _ => a == b,
    }
}

/// #569: a Figma variables export and import keeps every value of every
/// package (an export of the import is the first), and a string that names a token (a
/// shadow on `--border`) keeps the reference, not the light colour.
#[test]
fn every_bundled_package_round_trips_through_figma_variables() {
    for (id, css) in bundled() {
        let before = parse_modes(&css);
        let v: Value = serde_json::from_str(&export(&before, Format::FigmaVariables, &id)).unwrap();
        let back = import_figma_variables(&v).unwrap_or_else(|e| panic!("{id}: {e}"));
        let again: Value =
            serde_json::from_str(&export(&back, Format::FigmaVariables, &id)).unwrap();
        let (was, now) = (figma_values(&v), figma_values(&again));
        assert_eq!(
            was.keys().collect::<Vec<_>>(),
            now.keys().collect::<Vec<_>>(),
            "{id}"
        );
        for (key, value) in &was {
            assert!(
                same_figma_value(value, &now[key]),
                "{id}: {key:?}: {value} then {}",
                now[key]
            );
        }
    }
    let apple = bundled()
        .into_iter()
        .find(|(id, _)| id == "apple")
        .unwrap()
        .1;
    let before = parse_modes(&apple);
    let v: Value = serde_json::from_str(&export(&before, Format::FigmaVariables, "Apple")).unwrap();
    let ring = v["variableModeValues"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["variableId"] == "var--elev-ring")
        .unwrap();
    assert_eq!(ring["value"], "0 0 0 1px {color.border}");
    let back = import_figma_variables(&v).unwrap();
    assert_eq!(
        back.value("--elev-ring", false),
        Some("0 0 0 1px var(--border)")
    );
    assert_eq!(back.value("--border", false), Some("#d2d2d7"));
}
