//! Design-system tokens out and in (#528): `GET /api/design-systems/{id}/tokens`
//! in each format, `POST /api/design-systems/import` with `dtcg` and
//! `figmaVariables`, the refusals the UI words, and the hand-off's
//! `tokens.json`.

use crate::common::{Daemon, Options, content_root, daemon_with};
use od_contracts::{CreateProjectRequest, CreateProjectResponse};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

async fn daemon() -> Daemon {
    daemon_with(Options {
        content_root: Some(content_root()),
        ..Options::default()
    })
    .await
}

/// `(status, content type, disposition, body)` of a GET.
async fn get(d: &Daemon, path: &str) -> (u16, String, String, String) {
    let res = d
        .http
        .get(format!("{}{path}", d.base))
        .send()
        .await
        .unwrap();
    let header = |n: &str| {
        res.headers()
            .get(n)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_owned()
    };
    let (ct, cd) = (header("content-type"), header("content-disposition"));
    (res.status().as_u16(), ct, cd, res.text().await.unwrap())
}

async fn import(d: &Daemon, body: Value) -> (u16, Value) {
    let res = d.post("/api/design-systems/import", &body).await;
    let status = res.status().as_u16();
    (status, res.json().await.unwrap_or(Value::Null))
}

/// The token value `name` has in the kit of design system `id`.
async fn kit_token(d: &Daemon, id: &str, name: &str) -> Option<String> {
    let kit = d.get_json(&format!("/api/design-systems/{id}/kit")).await;
    kit["tokens"]
        .as_array()?
        .iter()
        .find(|t| t["name"] == name)
        .and_then(|t| t["value"].as_str())
        .map(str::to_owned)
}

async fn project_on(d: &Daemon, design_system: &str) -> String {
    let res: CreateProjectResponse = d
        .post(
            "/api/projects",
            &serde_json::to_value(CreateProjectRequest {
                name: "Hand-off".into(),
                design_system_id: Some(design_system.to_owned()),
                ..CreateProjectRequest::default()
            })
            .unwrap(),
        )
        .await
        .json()
        .await
        .unwrap();
    res.project.id
}

async fn handoff_prompt(d: &Daemon, project: &str) -> String {
    let (status, _, _, body) = get(d, &format!("/api/projects/{project}/handoff")).await;
    assert_eq!(status, 200, "{body}");
    serde_json::from_str::<Value>(&body).unwrap()["prompt"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[tokio::test]
async fn a_bundled_design_system_exports_each_format() {
    let d = daemon().await;
    let (s, ct, cd, body) = get(&d, "/api/design-systems/airbnb/tokens").await;
    assert_eq!(s, 200, "{body}");
    assert_eq!(ct, "application/json");
    assert!(cd.contains("tokens.json"), "{cd}");
    let dtcg: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(dtcg["color"]["accent"]["$type"], "color");
    assert_eq!(dtcg["color"]["accent"]["$value"], "#ff385c");

    let (s, ct, cd, css) = get(&d, "/api/design-systems/airbnb/tokens?format=tailwind-v4").await;
    assert_eq!(s, 200);
    assert!(ct.starts_with("text/css"), "{ct}");
    assert!(cd.contains("tailwind.theme.css"), "{cd}");
    assert!(css.contains("  --color-primary: #ff385c;"), "{css}");

    let (s, ct, _, js) = get(&d, "/api/design-systems/airbnb/tokens?format=tailwind-v3").await;
    assert_eq!(s, 200);
    assert!(ct.starts_with("text/javascript"), "{ct}");
    assert!(js.contains("module.exports = {"), "{js}");

    let (s, _, _, figma) = get(
        &d,
        "/api/design-systems/cloudflare-kumo/tokens?format=figma-variables",
    )
    .await;
    assert_eq!(s, 200);
    let figma: Value = serde_json::from_str(&figma).unwrap();
    let modes: Vec<&str> = figma["variableModes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["name"].as_str().unwrap())
        .collect();
    assert!(
        modes.contains(&"Light") && modes.contains(&"Dark"),
        "{modes:?}"
    );
}

#[tokio::test]
async fn an_unknown_format_or_design_system_is_refused() {
    let d = daemon().await;
    let (s, _, _, body) = get(&d, "/api/design-systems/airbnb/tokens?format=sass").await;
    assert_eq!(s, 400, "{body}");
    let (s, _, _, _) = get(&d, "/api/design-systems/no-such/tokens").await;
    assert_eq!(s, 404);
}

#[tokio::test]
async fn a_package_without_tokens_is_no_tokens() {
    let d = daemon().await;
    let (s, v) = import(
        &d,
        json!({ "name": "Bare", "css": ":root { --bg: #fff; --fg: #000; --accent: #f00; }" }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let dir = d.data.join("design-systems/bare");
    std::fs::write(dir.join("tokens.css"), "/* nothing */").unwrap();
    let (s, _, _, body) = get(&d, "/api/design-systems/user:bare/tokens").await;
    assert_eq!(s, 404, "{body}");
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["error"]["code"], "NO_TOKENS");
}

/// A FIFO in place of `tokens.css` (an agent editing the package can make
/// one) never keeps the export or the hand-off waiting.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fifo_at_tokens_css_never_waits() {
    let d = daemon().await;
    let (s, v) = import(
        &d,
        json!({ "name": "Piped", "css": ":root { --bg: #fff; --fg: #000; --accent: #f00; }" }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let project = project_on(&d, "user:piped").await;
    let at = d.data.join("design-systems/piped/tokens.css");
    std::fs::remove_file(&at).unwrap();
    nix::unistd::mkfifo(&at, nix::sys::stat::Mode::from_bits_truncate(0o644)).unwrap();
    let started = Instant::now();
    let (s, _, _, _) = get(&d, "/api/design-systems/user:piped/tokens").await;
    assert_eq!(s, 404);
    let prompt = handoff_prompt(&d, &project).await;
    assert!(!prompt.contains("tokens.json"), "{prompt}");
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[tokio::test]
async fn dtcg_and_figma_variables_import_as_a_new_package() {
    let d = daemon().await;
    let (_, _, _, dtcg) = get(&d, "/api/design-systems/airbnb/tokens").await;
    // As JSON.
    let (s, v) = import(
        &d,
        json!({ "name": "From DTCG", "dtcg": serde_json::from_str::<Value>(&dtcg).unwrap() }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["id"], "user:from-dtcg");
    assert_eq!(
        kit_token(&d, "user:from-dtcg", "--accent").await.as_deref(),
        Some("#ff385c")
    );
    let kit = d.get_json("/api/design-systems/user:from-dtcg/kit").await;
    assert!(
        kit["body"]
            .as_str()
            .unwrap()
            .contains("Imported from DTCG tokens.")
    );
    // As text, the way a paste sends it.
    let (s, v) = import(&d, json!({ "name": "Pasted", "dtcg": dtcg })).await;
    assert_eq!(s, 200, "{v}");

    let (_, _, _, figma) = get(
        &d,
        "/api/design-systems/cloudflare-kumo/tokens?format=figma-variables",
    )
    .await;
    let (s, v) = import(&d, json!({ "name": "From Figma", "figmaVariables": figma })).await;
    assert_eq!(s, 200, "{v}");
    let css = std::fs::read_to_string(d.data.join("design-systems/from-figma/tokens.css")).unwrap();
    assert!(
        css.contains("[data-theme=\"dark\"]"),
        "dark mode kept: {css}"
    );
}

#[tokio::test]
async fn a_token_file_that_cannot_be_read_is_refused_in_words_the_ui_shows() {
    let d = daemon().await;
    let refused = |body: Value| {
        let d = &d;
        async move {
            let (s, v) = import(d, body).await;
            (s, v["error"].clone())
        }
    };
    let (s, e) = refused(json!({ "name": "X", "dtcg": "{ not json" })).await;
    assert_eq!(
        (s, e["code"].as_str()),
        (400, Some("TOKENS_UNREADABLE")),
        "{e}"
    );
    assert!(e.get("params").is_none(), "no parser words: {e}");
    let (s, e) = refused(json!({ "name": "X", "dtcg": [1, 2] })).await;
    assert_eq!(
        (s, e["code"].as_str()),
        (400, Some("TOKENS_UNREADABLE")),
        "{e}"
    );
    let (s, e) = refused(json!({ "name": "X", "figmaVariables": { "nothing": true } })).await;
    assert_eq!(
        (s, e["code"].as_str()),
        (400, Some("TOKENS_UNREADABLE")),
        "{e}"
    );
    let (s, e) = refused(json!({ "name": "X", "dtcg": { "color": {
        "bg": { "$value": "#fff" }, "fg": { "$value": "#000" },
        "accent": { "$value": "red; } body { display: none" } } } }))
    .await;
    assert_eq!(
        (s, e["code"].as_str()),
        (400, Some("TOKENS_UNREADABLE")),
        "{e}"
    );
    assert_eq!(e["params"]["name"], "--accent");
    let many: serde_json::Map<String, Value> = (0..=od_content::design_kit::tokens_io::MAX_TOKENS)
        .map(|i| (format!("t{i}"), json!({ "$value": "1px" })))
        .collect();
    let (s, e) = refused(json!({ "name": "X", "dtcg": many })).await;
    assert_eq!(
        (s, e["code"].as_str()),
        (400, Some("TOO_MANY_TOKENS")),
        "{e}"
    );
    assert_eq!(e["params"]["max"], "2000");
    let huge = format!("{{\"a\": \"{}\"}}", "x".repeat(1024 * 1024 + 1));
    let (s, e) = refused(json!({ "name": "X", "dtcg": huge })).await;
    assert_eq!(
        (s, e["code"].as_str()),
        (413, Some("FILE_TOO_LARGE")),
        "{e}"
    );
    assert_eq!(e["params"]["maxMb"], "1");
    // The same file sent as JSON, not as its text.
    let huge = json!({ "a": "x".repeat(1024 * 1024 + 1) });
    let (s, e) = refused(json!({ "name": "X", "dtcg": huge })).await;
    assert_eq!(
        (s, e["code"].as_str()),
        (413, Some("FILE_TOO_LARGE")),
        "{e}"
    );
    assert_eq!(e["params"]["maxMb"], "1");
    let (s, e) =
        refused(json!({ "name": "X", "dtcg": { "space": { "s": { "$value": "4px" } } } })).await;
    assert_eq!(
        (s, e["code"].as_str()),
        (400, Some("TOKENS_MISSING_COLOURS")),
        "{e}"
    );
    // Nothing was installed by any of them.
    let list = d.get_json("/api/design-systems").await;
    let mine = list["designSystems"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["source"] == "user")
        .count();
    assert_eq!(mine, 0);
}

#[tokio::test]
async fn the_handoff_carries_the_design_systems_tokens() {
    let d = daemon().await;
    let project = project_on(&d, "airbnb").await;
    let prompt = handoff_prompt(&d, &project).await;
    assert!(prompt.contains("tokens.json"), "{prompt}");
    let block = prompt
        .split_once("```json\n")
        .unwrap()
        .1
        .split_once("\n```")
        .unwrap()
        .0;
    let tokens: Value = serde_json::from_str(block).unwrap();
    assert_eq!(tokens["color"]["accent"]["$value"], "#ff385c");

    let (plain, _) = d.project().await;
    assert!(!handoff_prompt(&d, &plain).await.contains("tokens.json"));
}

/// A design system deleted since the project was made leaves the hand-off
/// whole, without tokens.
#[tokio::test]
async fn a_handoff_whose_design_system_is_gone_still_answers() {
    let d = daemon().await;
    let (s, v) = import(
        &d,
        json!({ "name": "Gone", "css": ":root { --bg: #fff; --fg: #000; --accent: #f00; }" }),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let project = project_on(&d, "user:gone").await;
    assert!(handoff_prompt(&d, &project).await.contains("tokens.json"));
    let res = d
        .post("/api/design-systems/user:gone/delete", &json!({}))
        .await;
    assert!(res.status().is_success(), "{}", res.status());
    let prompt = handoff_prompt(&d, &project).await;
    assert!(!prompt.contains("tokens.json"), "{prompt}");
    assert!(prompt.contains("Implement the design"), "{prompt}");
}
