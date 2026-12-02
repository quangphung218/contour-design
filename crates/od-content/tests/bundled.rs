//! Loads the real `content/` folder and checks it against the folder count
//! and against golden output produced by the original app's TypeScript
//! loaders (`tests/fixtures/original-*.json`, see `tests/fixtures/README.md`).

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use od_content::{ContentIndex, ContentRoots};
use od_contracts::{DesignSystemSummary, SkillInfo, SkillMode};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn content_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content")
}

fn index() -> ContentIndex {
    ContentIndex::build(&ContentRoots::bundled(&content_root()))
}

/// Child folders of `dir` (what `ls -d */` would print).
fn dirs(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{} must exist: {e}", dir.display()))
        .map(|e| e.unwrap().path())
        .filter(|p| p.is_dir())
        .collect();
    out.sort();
    out
}

fn is_derived(id: &str) -> bool {
    id.contains(':')
}

#[test]
fn every_skill_folder_loads() {
    let idx = index();
    let folders = dirs(&content_root().join("skills"));
    assert!(folders.len() >= 150, "skills folder looks incomplete");
    let parents = idx
        .skills
        .iter()
        .filter(|s| !is_derived(&s.info.id))
        .count();
    assert_eq!(parents, folders.len(), "one skill per folder");
    for s in &idx.skills {
        assert!(SkillMode::ALL.contains(&s.info.mode));
        assert!(
            !s.body.is_empty() || s.info.id.contains(':'),
            "{} has a body",
            s.info.id
        );
    }
}

#[test]
fn every_design_template_folder_loads() {
    let idx = index();
    let folders = dirs(&content_root().join("design-templates"));
    assert!(
        folders.len() >= 100,
        "design-templates folder looks incomplete"
    );
    let parents = idx
        .design_templates
        .iter()
        .filter(|s| !is_derived(&s.info.id))
        .count();
    assert_eq!(parents, folders.len(), "one template per folder");
}

#[test]
fn every_design_system_folder_loads() {
    let idx = index();
    let folders = dirs(&content_root().join("design-systems"));
    let without_design_md: Vec<_> = folders
        .iter()
        .filter(|d| !d.join("DESIGN.md").is_file())
        .filter_map(|d| d.file_name().map(|n| n.to_string_lossy().into_owned()))
        .collect();
    assert_eq!(
        without_design_md,
        ["_schema"],
        "only the schema folder has no DESIGN.md"
    );
    assert_eq!(idx.design_systems.len(), folders.len() - 1);
}

#[test]
fn craft_lists_every_markdown_file() {
    let idx = index();
    let files = std::fs::read_dir(content_root().join("craft"))
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".md")
        })
        .count();
    assert_eq!(idx.craft.len(), files);
    assert!(idx.craft.iter().any(|c| c.id == "typography"));
}

/// Numbers compare by value: the original writes `1`, serde may write `1.0`.
fn normalize(v: Value) -> Value {
    match v {
        Value::Number(n) => n
            .as_f64()
            .and_then(serde_json::Number::from_f64)
            .map_or(Value::Number(n), Value::Number),
        Value::Array(items) => Value::Array(items.into_iter().map(normalize).collect()),
        Value::Object(map) => {
            Value::Object(map.into_iter().map(|(k, v)| (k, normalize(v))).collect())
        }
        other => other,
    }
}

fn golden(name: &str) -> BTreeMap<String, Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    let raw = std::fs::read_to_string(path).unwrap();
    let items: Vec<Value> = serde_json::from_str(&raw).unwrap();
    items
        .into_iter()
        .map(|v| {
            (
                v["id"].as_str().unwrap().to_owned(),
                normalize(as_yaml_reads(v)),
            )
        })
        .collect()
}

/// The original's output as Contour reads the same front matter, which
/// differs on purpose in two places only (`frontmatter.rs:coerce`):
/// a double-quoted string is unescaped as YAML does (the original kept
/// `\"`, the only escape in the bundled front matter), and a quoted list
/// item with a colon is one string (the original made `- "1:1 notes"` the
/// object `{"\"1": "1 notes\""}`).
fn as_yaml_reads(v: Value) -> Value {
    match v {
        Value::String(s) => Value::String(s.replace("\\\"", "\"")),
        Value::Array(items) => Value::Array(items.into_iter().map(as_yaml_reads).collect()),
        Value::Object(map) => {
            let mut map: serde_json::Map<String, Value> = map
                .into_iter()
                .map(|(k, v)| (k, as_yaml_reads(v)))
                .collect();
            if let Some(Value::Array(triggers)) = map.get_mut("triggers") {
                for t in triggers.iter_mut() {
                    let split = t.as_object().filter(|o| o.len() == 1).and_then(|o| {
                        let (k, v) = o.iter().next()?;
                        let k = k.strip_prefix('"')?;
                        let v = v.as_str()?.strip_suffix('"')?;
                        Some(format!("{k}:{v}"))
                    });
                    if let Some(s) = split {
                        *t = Value::String(s);
                    }
                }
            }
            Value::Object(map)
        }
        other => other,
    }
}

fn ours_skills(list: &[od_content::SkillEntry]) -> BTreeMap<String, Value> {
    list.iter()
        .map(|e| {
            let mut v = serde_json::to_value(&e.info).unwrap();
            // The golden run scanned a single root, so `source` is not comparable.
            v.as_object_mut().unwrap().remove("source");
            // Contour's own fields: the Home template search reads `tags`
            // and the card shows `shortName`; the original lists neither.
            v.as_object_mut().unwrap().remove("tags");
            v.as_object_mut().unwrap().remove("shortName");
            (e.info.id.clone(), normalize(v))
        })
        .collect()
}

/// A derived example's UI name and description come from `od.examples`,
/// which only Contour reads; every other field must still match.
fn without_example_text(mut map: BTreeMap<String, Value>) -> BTreeMap<String, Value> {
    for (id, v) in &mut map {
        if is_derived(id) {
            let o = v.as_object_mut().unwrap();
            o.remove("displayName");
            o.remove("descriptionI18n");
        }
    }
    map
}

fn assert_same(kind: &str, ours: &BTreeMap<String, Value>, theirs: &BTreeMap<String, Value>) {
    let ours_ids: Vec<_> = ours.keys().collect();
    let their_ids: Vec<_> = theirs.keys().collect();
    assert_eq!(ours_ids, their_ids, "{kind}: same ids as the original");
    let mismatches: Vec<String> = ours
        .iter()
        .filter(|(id, v)| theirs.get(*id) != Some(v))
        .map(|(id, v)| format!("{id}\n  ours:   {v}\n  theirs: {}", theirs[id]))
        .collect();
    assert!(
        mismatches.is_empty(),
        "{kind}: {} entries differ from the original:\n{}",
        mismatches.len(),
        mismatches.join("\n")
    );
}

/// Triggers Contour adds to bundled skills so the composer suggests them
/// for common prompts (`od-ui/tests/skill_suggest.rs`); the original app
/// never had them.
const CONTOUR_TRIGGERS: [(&str, &[&str]); 12] = [
    ("brandkit", &["logo", "logo design", "brand identity"]),
    (
        "copywriting",
        &["marketing email", "email marketing", "newsletter email"],
    ),
    (
        "data-report",
        &["dashboard", "data report", "kpi report", "infographic"],
    ),
    ("frontend-design", &["wireframe"]),
    (
        "imagegen-frontend-mobile",
        &["onboarding", "onboarding flow", "app onboarding"],
    ),
    (
        "mockup-device-3d",
        &["3d mockup", "device mockup", "iphone mockup"],
    ),
    ("poster-hero", &["poster", "share image"]),
    (
        "redesign-existing-projects",
        &["redesign", "homepage redesign"],
    ),
    (
        "resume-modern",
        &[
            "resume design",
            "resume template",
            "one-page resume",
            "my resume",
            "cv template",
            "my cv",
            "curriculum vitae",
        ],
    ),
    ("slides", &["pitch deck", "investor deck"]),
    (
        "social-x-post-card",
        &["social post", "social media post", "tweet", "x post"],
    ),
    (
        "video-hyperframes",
        &[
            "product video",
            "launch video",
            "promo video",
            "explainer video",
            "animated text",
        ],
    ),
];

/// `(skill, original trigger, Contour's)`: original triggers Contour
/// rewrote. "spring" alone suggested a UI animation skill for "spring sale".
const REWRITTEN_TRIGGERS: [(&str, &str, &str); 1] =
    [("ui-animation", "spring", "spring animation")];

/// `ours` with Contour's triggers taken out and the rewritten ones put
/// back as the original wrote them; fails when a listed trigger is not
/// there, or the original already had it.
fn as_original_triggers(
    mut ours: BTreeMap<String, Value>,
    theirs: &BTreeMap<String, Value>,
) -> BTreeMap<String, Value> {
    let list = |m: &BTreeMap<String, Value>, id: &str| -> Vec<Value> {
        m.get(id)
            .unwrap_or_else(|| panic!("{id} is a bundled skill"))["triggers"]
            .as_array()
            .unwrap()
            .clone()
    };
    for (id, added) in CONTOUR_TRIGGERS {
        let original = list(theirs, id);
        let mut triggers = list(&ours, id);
        for t in added {
            assert!(
                !original.contains(&Value::from(*t)),
                "{id}: the original already has {t:?}"
            );
            let at = triggers
                .iter()
                .position(|v| v == t)
                .unwrap_or_else(|| panic!("{id}: no Contour trigger {t:?}"));
            triggers.remove(at);
        }
        ours.get_mut(id).unwrap()["triggers"] = Value::Array(triggers);
    }
    for (id, original, contour) in REWRITTEN_TRIGGERS {
        let mut triggers = list(&ours, id);
        let at = triggers
            .iter()
            .position(|v| v == contour)
            .unwrap_or_else(|| panic!("{id}: no Contour trigger {contour:?}"));
        triggers[at] = Value::from(original);
        ours.get_mut(id).unwrap()["triggers"] = Value::Array(triggers);
    }
    ours
}

#[test]
fn skills_match_original_loader() {
    let idx = index();
    let theirs = golden("original-skills.json");
    assert_same(
        "skills",
        &as_original_triggers(ours_skills(&idx.skills), &theirs),
        &theirs,
    );
}

/// Templates left out of the bundle (NOTICE): OpenDesign's own marketing
/// page and deck, and the live-artifact template (decision #15).
const REMOVED_TEMPLATES: [&str; 3] = [
    "open-design-landing",
    "open-design-landing-deck",
    "live-artifact",
];

/// `(template, original Industry, Contour's)`: the "live-artifacts"
/// Industry named a feature Contour removed (decision #15).
const RETAGGED_SCENARIOS: [(&str, &str, &str); 2] = [
    (
        "social-media-matrix-tracker-template",
        "live-artifacts",
        "marketing",
    ),
    (
        "trading-analysis-dashboard-template",
        "live-artifacts",
        "finance",
    ),
];

/// Templates written for Contour (`od.origin: contour`): the original app
/// never had them, so the golden run cannot list them.
fn contour_only_templates() -> Vec<String> {
    dirs(&content_root().join("design-templates"))
        .into_iter()
        .filter_map(|dir| {
            let raw = std::fs::read_to_string(dir.join("SKILL.md")).unwrap();
            let (data, _) = od_content::frontmatter::parse(&raw).unwrap();
            (data["od"]["origin"] == "contour")
                .then(|| dir.file_name().unwrap().to_string_lossy().into_owned())
        })
        .collect()
}

/// Templates written for Contour, not copied from the original: the Motion
/// set (Industry "Motion"). The original loader never saw them.
const CONTOUR_SCENARIO: &str = "motion";

#[test]
fn design_templates_match_original_loader() {
    let idx = index();
    let mut theirs = golden("original-design-templates.json");
    theirs.retain(|id, _| {
        let parent = id.split(':').next().unwrap_or(id);
        !REMOVED_TEMPLATES.contains(&parent)
    });
    let contour_only = contour_only_templates();
    assert!(
        contour_only.iter().all(|id| !theirs.contains_key(id)),
        "an id marked `od.origin: contour` exists in the original app"
    );
    assert!(
        theirs
            .values()
            .all(|t| t["scenario"].as_str() != Some(CONTOUR_SCENARIO)),
        "the original has no {CONTOUR_SCENARIO} Industry"
    );
    let copied: Vec<_> = idx
        .design_templates
        .iter()
        .filter(|t| t.info.scenario != CONTOUR_SCENARIO)
        .cloned()
        .collect();
    let mut ours = ours_skills(&copied);
    ours.retain(|id, _| {
        let parent = id.split(':').next().unwrap_or(id);
        !contour_only.iter().any(|c| c == parent)
    });
    for (id, original, contour) in RETAGGED_SCENARIOS {
        assert_eq!(
            theirs[id]["scenario"], original,
            "{id}: the original's Industry"
        );
        let ours = ours.get_mut(id).unwrap();
        assert_eq!(ours["scenario"], contour, "{id}: Contour's Industry");
        ours["scenario"] = Value::from(original);
    }
    assert_same(
        "design-templates",
        &without_example_text(ours),
        &without_example_text(theirs),
    );
}

/// The Motion set: at least 5 finished examples and 26 templates, each a
/// video-mode HyperFrames composition of 5–15 s that ships its own
/// Apache-2.0 LICENSE and needs nothing from the network.
#[test]
fn motion_templates_ship_complete() {
    let idx = index();
    let root = content_root().join("design-templates");
    let duration =
        regex::Regex::new(r#"data-composition-id="main"[^>]*?data-duration="([0-9.]+)""#).unwrap();
    let banned = regex::Regex::new(
        r#"(?i)https?://(?:[^\s"'<>]*)|//cdn|@import|<link\b[^>]*stylesheet|<img\b|url\(|Math\.random|Date\.now|setTimeout|setInterval"#,
    )
    .unwrap();
    let comment = regex::Regex::new(r"(?s)/\*.*?\*/").unwrap();
    let fixed_px = regex::Regex::new(r"\b\d+(?:\.\d+)?px\b").unwrap();
    let clip_text = regex::Regex::new(r"(?i)background-clip\s*:\s*text").unwrap();
    let motion: Vec<_> = idx
        .design_templates
        .iter()
        .filter(|t| t.info.scenario == CONTOUR_SCENARIO)
        .collect();
    let kind = |k: &str| {
        motion
            .iter()
            .filter(|t| t.info.category.as_deref() == Some(k))
            .count()
    };
    assert!(
        kind("motion-example") >= 5,
        "examples: {}",
        kind("motion-example")
    );
    assert!(
        kind("motion-template") >= 26,
        "templates: {}",
        kind("motion-template")
    );
    assert_eq!(
        motion.len(),
        kind("motion-example") + kind("motion-template")
    );
    for t in motion {
        let id = &t.info.id;
        assert_eq!(t.info.mode, SkillMode::Video, "{id}");
        let dir = root.join(id);
        let license = std::fs::read_to_string(dir.join("LICENSE"))
            .unwrap_or_else(|e| panic!("{id}: LICENSE: {e}"));
        assert!(license.contains("Apache License"), "{id}: not Apache-2.0");
        assert!(
            !license.contains("Open Design"),
            "{id}: written for Contour, so its LICENSE credits no one else"
        );
        let html = std::fs::read_to_string(
            t.example_html()
                .unwrap_or_else(|| panic!("{id}: no example.html")),
        )
        .unwrap();
        let seconds: f64 = duration
            .captures(&html)
            .unwrap_or_else(|| panic!("{id}: no data-duration on the root"))[1]
            .parse()
            .unwrap();
        assert!((5.0..=15.0).contains(&seconds), "{id}: {seconds} s");
        assert!(
            html.contains("window.__timelines.main"),
            "{id}: no master timeline"
        );
        assert!(
            html.contains(r#"name="od-motion-output" content="video""#),
            "{id}"
        );
        // Fixed px would not scale with the preview: the stage is sized in
        // vw/vh and everything inside it in cqw. Comments may quote px.
        let code = comment.replace_all(&html, "");
        let px: Vec<&str> = fixed_px.find_iter(&code).map(|m| m.as_str()).collect();
        assert!(px.is_empty(), "{id}: fixed sizes {px:?}");
        // The Apache licence text names its own URL; the film names none.
        let hits: Vec<&str> = banned.find_iter(&html).map(|m| m.as_str()).collect();
        assert!(hits.is_empty(), "{id}: {hits:?}");
        // Gradient text shows in a browser but the MP4 renderer paints it
        // transparent, so the film would export without its words.
        assert!(
            !clip_text.is_match(&code),
            "{id}: background-clip: text renders transparent in the MP4"
        );
    }
}

/// One industry, one id: the Templates filter lists each id, so
/// "operation" next to "operations" read as two industries.
#[test]
fn no_industry_is_the_plural_of_another() {
    let idx = index();
    let ids: std::collections::BTreeSet<&str> = idx
        .design_templates
        .iter()
        .map(|t| t.info.scenario.as_str())
        .filter(|s| !s.is_empty())
        .collect();
    let twins: Vec<&str> = ids
        .iter()
        .copied()
        .filter(|id| ids.contains(format!("{id}s").as_str()))
        .collect();
    assert!(twins.is_empty(), "industries with a plural twin: {twins:?}");
}

/// Nothing that ships points an agent or a page at a removed template.
#[test]
fn no_content_names_a_removed_template() {
    let hits: Vec<String> = walk(&content_root())
        .into_iter()
        .filter(|path| {
            let bytes = std::fs::read(path).unwrap();
            REMOVED_TEMPLATES
                .iter()
                .any(|id| bytes.windows(id.len()).any(|w| w == id.as_bytes()))
        })
        .map(|path| path.display().to_string())
        .collect();
    assert!(
        hits.is_empty(),
        "files naming a removed template: {hits:#?}"
    );
}

/// Whether `dir` ships a license file of its own.
fn has_license(dir: &Path) -> bool {
    std::fs::read_dir(dir).unwrap().any(|e| {
        let name = e.unwrap().file_name().to_string_lossy().to_lowercase();
        name.starts_with("license") || name.starts_with("licence")
    })
}

/// A third-party upstream: a URL outside nexu-io, the OpenDesign org whose
/// work the top-level LICENSE (Apache-2.0) covers.
fn third_party(upstream: &str) -> bool {
    upstream.contains("://") && !upstream.contains("github.com/nexu-io/")
}

/// Every skill or template copied from a third party keeps its upstream's
/// LICENSE. A stub (a lone SKILL.md under 4 KB that points at its upstream
/// for the real files) copies nothing and needs none.
#[test]
fn every_third_party_entry_ships_its_license() {
    let mut missing = Vec::new();
    for kind in ["skills", "design-templates"] {
        for dir in dirs(&content_root().join(kind)) {
            let raw = std::fs::read_to_string(dir.join("SKILL.md")).unwrap();
            let (data, _) = od_content::frontmatter::parse(&raw).unwrap();
            let data = Value::Object(data);
            let upstream = data["od"]["upstream"]
                .as_str()
                .or_else(|| data["upstream"].as_str())
                .unwrap_or_default();
            let files = walk(&dir);
            let stub = files.len() == 1 && raw.len() < 4096;
            if third_party(upstream) && !stub && !has_license(&dir) {
                missing.push(format!(
                    "{kind}/{} ({upstream})",
                    dir.file_name().unwrap().to_string_lossy()
                ));
            }
        }
    }
    for dir in dirs(&content_root().join("design-systems")) {
        let Ok(raw) = std::fs::read_to_string(dir.join("manifest.json")) else {
            continue;
        };
        let manifest: Value = serde_json::from_str(&raw).unwrap();
        let source = manifest["source"].to_string();
        if third_party(&source) && !has_license(&dir) {
            missing.push(format!(
                "design-systems/{} ({source})",
                dir.file_name().unwrap().to_string_lossy()
            ));
        }
    }
    // Whole folders derived from MIT projects (refero_skill; awesome-design-md
    // and the other design-system catalogues).
    for folder in ["craft", "design-systems"] {
        if !has_license(&content_root().join(folder)) {
            missing.push(folder.to_owned());
        }
    }
    assert!(
        missing.is_empty(),
        "third-party content without a LICENSE: {missing:#?}"
    );
}

/// Every file under `dir`, recursively.
fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            out.extend(walk(&path));
        } else {
            out.push(path);
        }
    }
    out
}

/// Files whose Google Fonts URL is data, not a font the page loads:
/// brand-extract's `googleFontsUrl` describes the brand it extracted.
const GOOGLE_FONTS_ALLOWED: &[&str] = &["skills/brand-extract/SKILL.md"];

/// Studio blocks web fonts in preview, PDF and PNG, and the agent copies
/// whatever a template links, so a Google Fonts `<link>` or `@import` in a
/// bundled page or in a DESIGN.md snippet shows the blocked-font notice and
/// makes the HTML export render a different font from the preview.
#[test]
fn no_bundled_page_loads_google_fonts() {
    let root = content_root();
    let mut hits = Vec::new();
    let mut allowed_seen = Vec::new();
    let mut checked = 0;
    for kind in ["skills", "design-systems", "design-templates"] {
        for path in walk(&root.join(kind)) {
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
            if !["html", "css", "md"].contains(&ext) {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            checked += 1;
            let rel = path
                .strip_prefix(&root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let found = ["fonts.googleapis.com", "fonts.gstatic.com"]
                .iter()
                .any(|host| text.contains(host));
            if !found {
                continue;
            }
            if GOOGLE_FONTS_ALLOWED.contains(&rel.as_str()) {
                allowed_seen.push(rel);
            } else {
                hits.push(rel);
            }
        }
    }
    hits.sort();
    assert!(checked >= 1000, "only {checked} files checked");
    assert!(
        hits.is_empty(),
        "{} files load Google Fonts; use a system font stack: {hits:#?}",
        hits.len()
    );
    allowed_seen.sort();
    assert_eq!(
        allowed_seen, GOOGLE_FONTS_ALLOWED,
        "an allowlist entry no longer names Google Fonts; drop it"
    );
}

/// English text of an i18n map.
fn en(map: Option<&BTreeMap<String, String>>) -> Option<&str> {
    map.and_then(|m| m.get("en")).map(String::as_str)
}

/// Mode inference reads the whole body, so a page that says "not animated"
/// once is filed as video. Bundled templates state their mode instead.
#[test]
fn every_design_template_declares_its_mode() {
    let undeclared: Vec<String> = dirs(&content_root().join("design-templates"))
        .iter()
        .filter_map(|dir| {
            let raw = std::fs::read_to_string(dir.join("SKILL.md")).unwrap();
            let (data, _) = od_content::frontmatter::parse(&raw).unwrap();
            let declared = data["od"]["mode"]
                .as_str()
                .and_then(SkillMode::parse)
                .is_some();
            (!declared).then(|| dir.file_name().unwrap().to_string_lossy().into_owned())
        })
        .collect();
    assert!(undeclared.is_empty(), "no od.mode: {undeclared:?}");
    let idx = index();
    let mode = |id: &str| {
        idx.design_templates
            .iter()
            .find(|t| t.info.id == id)
            .unwrap()
            .info
            .mode
    };
    assert_eq!(mode("web-prototype-taste-brutalist"), SkillMode::Prototype);
    assert_eq!(mode("html-ppt-taste-brutalist"), SkillMode::Deck);
    // Platform is inferred from the body too: a "Mobile:" checklist line
    // must not file a desktop page under Mobile.
    let platform = |id: &str| {
        idx.design_templates
            .iter()
            .find(|t| t.info.id == id)
            .unwrap()
            .info
            .platform
    };
    assert_eq!(
        platform("web-prototype-taste-soft"),
        Some(od_contracts::Platform::Desktop)
    );
}

/// What the Templates page shows: a name in words, not an id, and a
/// description for people. The agent-facing `description` (with "Use when
/// the brief asks for…") stays for routing but is never the card text.
#[test]
fn design_templates_have_text_for_people() {
    let trigger = regex::Regex::new(
        r"(?i)\b(use|trigger|select)(ed)?( this)?( template| skill)?( when| by)\b|\bwhen (the )?(user|brief)|\b(brief|user)s? (asks?|mentions?|wants?)",
    )
    .unwrap();
    let idx = index();
    let mut seen: BTreeMap<String, String> = BTreeMap::new();
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    let mut problems = Vec::new();
    for t in &idx.design_templates {
        let id = &t.info.id;
        match en(t.info.display_name.as_ref()) {
            Some(name) if !name.trim().is_empty() => {
                if let Some(other) = names.insert(name.to_owned(), id.clone()) {
                    problems.push(format!("{id}: same name as {other}"));
                }
            }
            _ => problems.push(format!("{id}: no en_name")),
        }
        let Some(text) = en(t.info.description_i18n.as_ref()) else {
            problems.push(format!("{id}: no en_description"));
            continue;
        };
        if trigger.is_match(text) {
            problems.push(format!("{id}: agent wording in {text:?}"));
        }
        // Sample decks are about made-up companies, not about this app:
        // "Contour Teams" or "Contour's Series A" would read as real.
        if ["OpenDesign", "Open Design", "Open-Design"]
            .iter()
            .any(|n| text.contains(n))
        {
            problems.push(format!("{id}: names the original app in {text:?}"));
        }
        if let Some(other) = seen.insert(text.to_owned(), id.clone()) {
            problems.push(format!("{id}: same description as {other}"));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn design_systems_match_original_loader() {
    let idx = index();
    let ours: BTreeMap<String, Value> = idx
        .design_systems
        .iter()
        .map(|d| {
            let mut v = serde_json::to_value(&d.summary).unwrap();
            // Contour-only fields; every field the original has must match.
            let o = v.as_object_mut().unwrap();
            o.remove("description");
            o.remove("brand");
            (d.summary.id.clone(), normalize(v))
        })
        .collect();
    assert_same(
        "design-systems",
        &ours,
        &golden("original-design-systems.json"),
    );
}

#[test]
fn featured_entries_sort_first() {
    let idx = index();
    let ranks: Vec<f64> = idx
        .skills
        .iter()
        .map(|s| s.info.featured.unwrap_or(f64::INFINITY))
        .collect();
    assert!(ranks.windows(2).all(|w| w[0] <= w[1]));
}

#[test]
fn typed_round_trip() {
    let idx = index();
    let info: &SkillInfo = &idx.skills[0].info;
    let back: SkillInfo = serde_json::from_value(serde_json::to_value(info).unwrap()).unwrap();
    assert_eq!(&back, info);
    let ds: &DesignSystemSummary = &idx.design_systems[0].summary;
    let back: DesignSystemSummary =
        serde_json::from_value(serde_json::to_value(ds).unwrap()).unwrap();
    assert_eq!(&back, ds);
}

/// The `data-od-tweaks` declaration the preview bridge reads must reach
/// the agent: in the designer charter of every design-mode prompt, and in
/// the tweaks template when it is the active skill. The retired markers
/// (`EDITMODE` comments, `__edit_mode_*` messages) are only named as
/// things not to do.
#[test]
fn prompt_teaches_the_tweaks_declaration() {
    use od_content::prompt::{PromptInput, compose_instructions};
    let idx = index();
    let tweaks = idx
        .design_templates
        .iter()
        .find(|t| t.info.id == "tweaks")
        .expect("tweaks template");

    let plain = compose_instructions(&PromptInput::default());
    assert!(plain.contains("## Tweaks (in-design controls)"));
    assert!(plain.contains(r#"<script type="application/json" data-od-tweaks>"#));
    assert!(plain.contains("window.addEventListener('od:tweak'"));
    assert!(!plain.contains("/*EDITMODE-BEGIN*/"), "old marker example");
    assert!(!plain.contains("TWEAK_DEFAULTS"), "old marker example");

    let with_skill = compose_instructions(&PromptInput {
        skills: &[tweaks],
        ..PromptInput::default()
    });
    let skill = &with_skill[with_skill
        .find("## Active skill — tweaks")
        .expect("skill block")..];
    assert!(skill.contains("## Host integration contract (REQUIRED)"));
    assert!(skill.contains(r#"<script type="application/json" data-od-tweaks>"#));
    assert!(skill.contains("window.__odBridge"));
    assert!(
        !skill.contains("{ type: '__edit_mode_available'"),
        "old protocol"
    );
    assert!(!skill.contains("Protocol B"), "old protocol");

    // Chat mode has no designer charter, so no tweaks contract either.
    let chat = compose_instructions(&PromptInput {
        session_mode: od_contracts::SessionMode::Chat,
        ..PromptInput::default()
    });
    assert!(!chat.contains("data-od-tweaks"));
}

/// Brand-named design systems ship with a non-affiliation note
/// (`docs/decisions.md` §3): each states its brand in `manifest.json`, the
/// app shows the note, and NOTICE lists the same brands.
#[test]
fn brand_named_design_systems_are_listed_in_notice() {
    // CRLF when git checks it out on Windows.
    let notice = std::fs::read_to_string(content_root().join("../NOTICE"))
        .unwrap()
        .replace("\r\n", "\n");
    let idx = index();
    let brands: Vec<(String, String)> = idx
        .design_systems
        .iter()
        .filter_map(|d| {
            let brand = d.manifest.as_ref()?.get("brand")?.as_str()?;
            Some((d.summary.id.clone(), brand.to_owned()))
        })
        .collect();
    assert!(brands.len() >= 90, "{} brand-named systems", brands.len());
    for id in ["airbnb", "apple", "stripe", "material"] {
        assert!(brands.iter().any(|(b, _)| b == id), "{id} names its brand");
    }
    for id in ["minimal", "editorial", "default"] {
        assert!(!brands.iter().any(|(b, _)| b == id), "{id} is not a brand");
    }
    let listed = &notice[notice.find("\nTrademarks\n").expect("Trademarks section")..];
    assert!(listed.contains(&format!("\n{} of the 152 design systems", brands.len())));
    let missing: Vec<_> = brands
        .iter()
        .filter(|(_, b)| !listed.contains(&format!("{b},")) && !listed.contains(&format!("{b}.")))
        .collect();
    assert!(missing.is_empty(), "not in NOTICE: {missing:?}");
}

/// The design system page and the Home picker describe the look, never the
/// bundled maintainer note ("Bundled OpenDesign package for X, derived from
/// curated DESIGN.md…") that `summary` keeps for parity.
#[test]
fn design_systems_have_a_description_for_people() {
    let idx = index();
    let bad: Vec<String> = idx
        .design_systems
        .iter()
        .filter(|d| {
            let t = &d.summary.description;
            t.trim().is_empty() || t.contains(" package for ") || t.contains("OpenDesign")
        })
        .map(|d| format!("{}: {:?}", d.summary.id, d.summary.description))
        .collect();
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    let lingo = idx
        .design_systems
        .iter()
        .find(|d| d.summary.id == "lingo")
        .unwrap();
    assert!(
        lingo
            .summary
            .description
            .starts_with("Playful, minimal design"),
        "{:?}",
        lingo.summary.description
    );
    let airbnb = idx
        .design_systems
        .iter()
        .find(|d| d.summary.id == "airbnb")
        .unwrap();
    assert_eq!(airbnb.summary.brand.as_deref(), Some("Airbnb"));
}
