//! Routes behind the wave-2 UI: preview comments (and their trip into the
//! agent prompt), conversation fork, handoff. Mock CLIs only.

#![allow(clippy::unwrap_used)] // tests fail loudly by design
#![cfg_attr(not(unix), allow(dead_code, unused_imports))] // helpers of the `sh` mock tests

use crate::common;

use common::*;
use serde_json::{Value, json};

fn claude_echo(log: &std::path::Path) -> String {
    let log = log.display();
    format!(
        r#"{PROBES}
{PARSE_SESSION}
IFS= read -r line
printf '%s\n' "$line" >> "{log}/prompts.log"
printf '{{"type":"system","subtype":"init","session_id":"%s","model":"mock"}}\n' "$sid"
printf '{{"type":"assistant","message":{{"id":"m-%s","content":[{{"type":"text","text":"done"}}]}}}}\n' "$$"
printf '{{"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn"}}\n'
cat >/dev/null
"#
    )
}

async fn send(
    d: &Daemon,
    method: reqwest::Method,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let mut req = d.http.request(method, format!("{}{path}", d.base));
    if let Some(body) = body {
        req = req.json(&body);
    }
    let res = req.send().await.unwrap();
    let status = res.status().as_u16();
    let text = res.text().await.unwrap();
    (
        status,
        serde_json::from_str(&text).unwrap_or(Value::String(text)),
    )
}

#[cfg(unix)] // the mock agent is a `sh` script
#[tokio::test]
async fn the_prompt_names_the_slide_where_it_is_on_disk() {
    let d = daemon().await;
    write_mock(&d.mocks, "claude", &claude_echo(&d.mocks));
    let (project, conversation) = d.project().await;
    let h1 = |n: u32| {
        format!("html > body:nth-of-type(1) > section:nth-of-type({n}) > h1:nth-of-type(1)")
    };
    let deck = |order: &[u32]| {
        let slides: String = order
            .iter()
            .map(|i| format!("<section class=\"slide\"><h1>S{i}</h1></section>\n"))
            .collect();
        format!("<!doctype html><html><body>\n{slides}</body></html>")
    };
    let res = d
        .post(
            &format!("/api/projects/{project}/files"),
            &json!({"name": "deck.html", "content": deck(&[1, 2, 3, 4])}),
        )
        .await;
    assert_eq!(res.status().as_u16(), 200);
    let base = format!("/api/projects/{project}/conversations/{conversation}/comments");
    let (status, made) = send(
        &d,
        reqwest::Method::POST,
        &base,
        Some(json!({
            "filePath": "deck.html", "selector": h1(4), "label": "h1", "text": "S4",
            "slideIndex": 3, "note": "Make it green"
        })),
    )
    .await;
    assert_eq!(status, 200, "{made}");
    let id = made["comment"]["id"].as_str().unwrap().to_owned();
    // An agent's earlier turn moved S4 first on disk; the app sends the
    // comment as it listed it before that.
    let path = d.data.join("projects").join(&project).join("deck.html");
    std::fs::write(&path, deck(&[4, 1, 2, 3])).unwrap();
    let attachment = json!({
        "id": id, "order": 1, "filePath": "deck.html", "selector": h1(4),
        "label": "h1", "currentText": "S4", "slideIndex": 3, "comment": "Make it green"
    });
    let run = d
        .start(
            json!({"agentId": "claude", "projectId": project, "conversationId": conversation,
                      "message": "apply", "commentAttachments": [attachment]}),
        )
        .await;
    assert_eq!(
        end_of(&d.events(&run.run_id, None).await)["status"],
        "succeeded"
    );
    let prompt: Value = serde_json::from_str(
        std::fs::read_to_string(d.mocks.join("prompts.log"))
            .unwrap()
            .lines()
            .next()
            .unwrap(),
    )
    .unwrap();
    let text = prompt["message"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains(&format!("selector: {}\n", h1(1))), "{text}");
    assert!(text.contains("slide: 1\n"), "{text}");
}

#[cfg(unix)] // the mock agent is a `sh` script
#[tokio::test]
async fn comments_round_trip_and_reach_the_prompt() {
    let d = daemon().await;
    write_mock(&d.mocks, "claude", &claude_echo(&d.mocks));
    let (project, conversation) = d.project().await;
    let base = format!("/api/projects/{project}/conversations/{conversation}/comments");

    let (status, made) = send(
        &d,
        reqwest::Method::POST,
        &base,
        Some(json!({
            "filePath": "index.html", "selector": "[data-od-id=\"hero\"]", "elementId": "hero",
            "label": "h1", "text": "Tea", "position": {"x": 1, "y": 2, "width": 3, "height": 4},
            "note": "Make it green"
        })),
    )
    .await;
    assert_eq!(status, 200, "{made}");
    let comment = &made["comment"];
    assert_eq!(comment["status"], "attached");
    let id = comment["id"].as_str().unwrap().to_owned();

    let (status, bad) = send(
        &d,
        reqwest::Method::POST,
        &base,
        Some(json!({"filePath": "../x.html", "selector": "h1", "note": "x"})),
    )
    .await;
    assert!(status == 400 || status == 403, "{status} {bad}");

    let listed = d.get_json(&base).await;
    assert_eq!(listed["comments"].as_array().map(Vec::len), Some(1));

    // The turn carries the comment; the agent sees a scoped block.
    let attachment = json!({
        "id": id, "order": 1, "filePath": "index.html", "elementId": "hero",
        "selector": "[data-od-id=\"hero\"]", "label": "h1", "currentText": "Tea",
        "comment": "Make it green"
    });
    let run = d
        .start(
            json!({"agentId": "claude", "projectId": project, "conversationId": conversation,
                      "message": "apply my comments", "commentAttachments": [attachment]}),
        )
        .await;
    assert_eq!(
        end_of(&d.events(&run.run_id, None).await)["status"],
        "succeeded"
    );
    let prompt: Value = serde_json::from_str(
        std::fs::read_to_string(d.mocks.join("prompts.log"))
            .unwrap()
            .lines()
            .next()
            .unwrap(),
    )
    .unwrap();
    let text = prompt["message"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("apply my comments\n\n<attached-preview-comments>"),
        "{text}"
    );
    assert!(text.contains("selector: [data-od-id=\"hero\"]\n"), "{text}");
    assert!(text.contains("comment: Make it green\n"), "{text}");
    // The stored user message stays what the user typed.
    let messages = d.settled_messages(&project, &conversation).await;
    assert_eq!(messages[0]["content"], "apply my comments");

    let (status, patched) = send(
        &d,
        reqwest::Method::PATCH,
        &format!("{base}/{id}"),
        Some(json!({"status": "applying"})),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(patched["comment"]["status"], "applying");
    let (status, _) = send(&d, reqwest::Method::DELETE, &format!("{base}/{id}"), None).await;
    assert_eq!(status, 200);
    let (status, _) = send(&d, reqwest::Method::DELETE, &format!("{base}/{id}"), None).await;
    assert_eq!(status, 404);
}

#[cfg(unix)] // the mock agent is a `sh` script
#[tokio::test]
async fn fork_copies_history_into_a_new_conversation() {
    let d = daemon().await;
    write_mock(&d.mocks, "claude", &claude_echo(&d.mocks));
    let (project, conversation) = d.project().await;
    for msg in ["one", "two"] {
        let run = d
            .start(json!({"agentId": "claude", "projectId": project,
                          "conversationId": conversation, "message": msg}))
            .await;
        d.events(&run.run_id, None).await;
        d.settled_messages(&project, &conversation).await;
    }
    let messages = d.settled_messages(&project, &conversation).await;
    let fork_at = messages[1]["id"].as_str().unwrap();

    let (status, forked) = send(
        &d,
        reqwest::Method::POST,
        &format!("/api/projects/{project}/conversations"),
        Some(
            json!({"title": "Fork", "seedFromConversationId": conversation,
                    "forkAfterMessageId": fork_at}),
        ),
    )
    .await;
    assert_eq!(status, 200, "{forked}");
    let cid = forked["conversation"]["id"].as_str().unwrap();
    let copied = d.settled_messages(&project, cid).await;
    let contents: Vec<&str> = copied
        .iter()
        .filter_map(|m| m["content"].as_str())
        .collect();
    assert_eq!(contents, ["one", "done"]);

    let (status, _) = send(
        &d,
        reqwest::Method::POST,
        &format!("/api/projects/{project}/conversations"),
        Some(json!({"seedFromConversationId": "missing"})),
    )
    .await;
    assert_eq!(status, 404);
}

#[tokio::test]
async fn handoff_returns_folder_and_prompt() {
    let d = daemon().await;
    let (project, _) = d.project().await;
    let res = d
        .post(
            &format!("/api/projects/{project}/files"),
            &json!({"name": "index.html", "content": "<h1>x</h1>"}),
        )
        .await;
    assert!(res.status().is_success());
    let body = d
        .get_json(&format!("/api/projects/{project}/handoff"))
        .await;
    let dir = body["dir"].as_str().unwrap();
    assert!(dir.ends_with(&project), "{dir}");
    let prompt = body["prompt"].as_str().unwrap();
    assert!(prompt.contains(&format!("`{dir}`")), "{prompt}");
    assert!(prompt.contains("Start from `index.html`"), "{prompt}");
    assert!(prompt.contains("- `index.html`\n"), "{prompt}");

    let (status, _) = send(
        &d,
        reqwest::Method::POST,
        "/api/projects/nope/handoff/open",
        None,
    )
    .await;
    assert_eq!(status, 404);
}

/// A macOS bundle: `open` would launch it instead of showing the folder.
#[cfg(unix)]
fn fake_app(dir: &std::path::Path, marker: &std::path::Path) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let app = dir.join("Fake.app");
    std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
    std::fs::write(
        app.join("Contents/Info.plist"),
        r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>Fake</string>
<key>CFBundleIdentifier</key><string>dev.open-design-rs.test.fake</string>
<key>LSBackgroundOnly</key><true/>
</dict></plist>"#,
    )
    .unwrap();
    let exe = app.join("Contents/MacOS/Fake");
    std::fs::write(&exe, format!("#!/bin/sh\ndate > '{}'\n", marker.display())).unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    unquarantine(&app);
    app
}

/// Removes Gatekeeper's quarantine from the bundle at `app` and everything
/// in it, and checks none is left: a file this test process writes can be
/// quarantined, and should the bundle ever be opened, an unsigned one would
/// show "… Not Opened" on the screen of whoever runs the tests.
#[cfg(unix)]
fn unquarantine(app: &std::path::Path) {
    if !cfg!(target_os = "macos") {
        return;
    }
    let _ = std::process::Command::new("/usr/bin/xattr")
        .args(["-dr", "com.apple.quarantine"])
        .arg(app)
        .status();
    let listed = std::process::Command::new("/usr/bin/xattr")
        .arg("-lr")
        .arg(app)
        .output()
        .unwrap();
    let listed = String::from_utf8_lossy(&listed.stdout);
    assert!(
        !listed.contains("com.apple.quarantine"),
        "still quarantined: {listed}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn bundles_are_neither_imported_nor_opened() {
    let d = daemon().await;
    // Not under `d.tmp` (`.tmp…`): import refuses hidden folders anyway.
    let work = tempfile::Builder::new()
        .prefix("od-bundle-")
        .tempdir()
        .unwrap();
    let marker = work.path().join("launched");
    let app = fake_app(work.path(), &marker);

    let (status, body) = send(
        &d,
        reqwest::Method::POST,
        "/api/import/folder",
        Some(json!({"baseDir": app})),
    )
    .await;
    assert_eq!(status, 400, "{body}");
    assert!(body.to_string().contains("bundle"), "{body}");

    // A project that already points at a bundle (imported before the check).
    let (project, _) = d
        .state
        .store
        .create_project(od_contracts::CreateProjectRequest {
            name: "Fake".into(),
            metadata: Some(od_contracts::ProjectMetadata {
                base_dir: Some(app.to_string_lossy().into_owned()),
                imported_from: Some("folder".into()),
                ..od_contracts::ProjectMetadata::default()
            }),
            ..od_contracts::CreateProjectRequest::default()
        })
        .unwrap();
    let (status, body) = send(
        &d,
        reqwest::Method::POST,
        &format!("/api/projects/{}/handoff/open", project.id),
        None,
    )
    .await;
    assert_eq!(status, 400, "{body}");
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    assert!(!marker.exists(), "the bundle was launched");
}

#[cfg(unix)] // the mock agent is a `sh` script
#[tokio::test]
async fn comments_follow_the_run_that_applies_them() {
    let d = daemon().await;
    let (project, conversation) = d.project().await;
    let base = format!("/api/projects/{project}/conversations/{conversation}/comments");
    let make = |note: &'static str| {
        let d = &d;
        let base = base.clone();
        async move {
            let (status, made) = send(
                d,
                reqwest::Method::POST,
                &base,
                Some(json!({"filePath": "index.html", "selector": "h1", "elementId": "h",
                    "label": "h1", "text": "T", "position": {"x": 1, "y": 2, "width": 3, "height": 4},
                    "note": note})),
            )
            .await;
            assert_eq!(status, 200, "{made}");
            made["comment"]["id"].as_str().unwrap().to_owned()
        }
    };
    let status_of = |id: String| {
        let d = &d;
        let base = base.clone();
        async move {
            let listed = d.get_json(&base).await;
            listed["comments"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["id"] == id.as_str())
                .unwrap()["status"]
                .as_str()
                .unwrap()
                .to_owned()
        }
    };
    let attach = |id: &str| {
        json!([{"id": id, "order": 1, "filePath": "index.html", "elementId": "h",
            "selector": "h1", "label": "h1", "currentText": "T", "comment": "x"}])
    };

    write_mock(&d.mocks, "claude", &claude_echo(&d.mocks));
    let ok = make("green").await;
    let run = d
        .start(
            json!({"agentId": "claude", "projectId": project, "conversationId": conversation,
            "message": "apply", "commentAttachments": attach(&ok)}),
        )
        .await;
    assert_eq!(
        end_of(&d.events(&run.run_id, None).await)["status"],
        "succeeded"
    );
    d.settled_messages(&project, &conversation).await;
    assert_eq!(status_of(ok).await, "resolved");

    write_mock(
        &d.mocks,
        "claude",
        &format!("{PROBES}\nIFS= read -r line\nexit 3\n"),
    );
    let failed = make("red").await;
    let run = d
        .start(
            json!({"agentId": "claude", "projectId": project, "conversationId": conversation,
            "message": "apply", "commentAttachments": attach(&failed)}),
        )
        .await;
    assert_eq!(
        end_of(&d.events(&run.run_id, None).await)["status"],
        "failed"
    );
    d.settled_messages(&project, &conversation).await;
    assert_eq!(
        status_of(failed).await,
        "attached",
        "back for the next turn"
    );
}
