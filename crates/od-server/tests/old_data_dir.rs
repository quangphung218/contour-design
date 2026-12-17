//! A data folder a beta.82/83 build left, holding GenUI surfaces,
//! Crystallize packets and proposals and Live artifacts (removed, decision
//! #15): Contour starts on it, the project opens, lists, previews and
//! exports, an old run replays, a plugin that still names the removed parts
//! runs, the removed routes answer a JSON 404, and no old file changes.

#![allow(clippy::unwrap_used)] // tests fail loudly by design
#![cfg(unix)] // the mock agent is an `sh` script

use crate::common;

use common::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn claude() -> String {
    format!(
        r#"{PROBES}
{PARSE_SESSION}
IFS= read -r line
printf '{{"type":"system","subtype":"init","session_id":"%s","model":"mock"}}\n' "$sid"
printf '{{"type":"assistant","message":{{"id":"m-%s","content":[{{"type":"text","text":"ok"}}]}}}}\n' "$$"
printf '{{"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn","usage":{{"input_tokens":1}}}}\n'
cat >/dev/null
"#
    )
}

fn write(path: &Path, bytes: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

fn sha256(path: &Path) -> String {
    Sha256::digest(std::fs::read(path).unwrap())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Every file under `root`, by path, with the sha256 of its bytes.
fn digests(root: &Path) -> BTreeMap<PathBuf, String> {
    let mut out = BTreeMap::new();
    let mut todo = vec![root.to_path_buf()];
    while let Some(dir) = todo.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                todo.push(path);
            } else {
                let sum = sha256(&path);
                out.insert(path, sum);
            }
        }
    }
    out
}

/// The `genui.sqlite` beta.83 wrote, with one answered surface.
fn old_genui_db(path: &Path, project: &str, run: &str) {
    let db = rusqlite::Connection::open(path).unwrap();
    db.execute_batch(
        "CREATE TABLE genui_surfaces (
            id TEXT PRIMARY KEY, project_id TEXT NOT NULL, conversation_id TEXT,
            run_id TEXT, plugin_id TEXT NOT NULL, surface_id TEXT NOT NULL,
            kind TEXT NOT NULL, persist TEXT NOT NULL, schema_digest TEXT,
            spec_json TEXT NOT NULL, value_json TEXT, status TEXT NOT NULL,
            responded_by TEXT, requested_at INTEGER NOT NULL, responded_at INTEGER,
            expires_at INTEGER);
         CREATE INDEX genui_by_run ON genui_surfaces(run_id, surface_id);",
    )
    .unwrap();
    db.execute(
        "INSERT INTO genui_surfaces VALUES ('g1', ?1, NULL, ?2, 'old-plugin', 'confirm',
         'confirmation', 'project', NULL, '{}', '{\"ok\":true}', 'answered', 'user', 1, 2, NULL)",
        [project, run],
    )
    .unwrap();
}

/// Puts a `genui_surface_request` and its answer before the run's last
/// event, as an old plugin run streamed them (`state.json` counts them).
fn old_genui_events(events: &Path, run: &str) {
    let text = std::fs::read_to_string(events).unwrap();
    let mut lines: Vec<Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let end = lines.pop().unwrap();
    for kind in ["genui_surface_request", "genui_surface_response"] {
        lines.push(json!({ "id": 0, "event": kind,
            "data": { "kind": kind, "runId": run, "surfaceId": "confirm" } }));
    }
    lines.push(end);
    let mut out = String::new();
    for (i, mut line) in lines.into_iter().enumerate() {
        line["id"] = json!(i as u64 + 1);
        out.push_str(&line.to_string());
        out.push('\n');
    }
    std::fs::write(events, out).unwrap();
    let state = events.with_file_name("state.json");
    let mut meta: Value = serde_json::from_slice(&std::fs::read(&state).unwrap()).unwrap();
    meta["lastEventId"] = json!(meta["lastEventId"].as_u64().unwrap() + 2);
    std::fs::write(state, meta.to_string()).unwrap();
}

/// The removed routes, as the beta.83 UI and CLI called them.
fn removed_routes(project: &str, run: &str) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    for path in [
        format!("/api/runs/{run}/genui"),
        format!("/api/runs/{run}/genui/confirm"),
        format!("/api/projects/{project}/genui"),
        "/api/automation-proposals".to_owned(),
        "/api/automation-proposals/p1".to_owned(),
        "/api/automation-source-packets".to_owned(),
        format!("/api/live-artifacts?projectId={project}"),
        format!("/api/live-artifacts/a1?projectId={project}"),
        format!("/api/live-artifacts/a1/preview?projectId={project}"),
        format!("/api/live-artifacts/a1/template?projectId={project}"),
        format!("/api/live-artifacts/a1/refreshes?projectId={project}"),
        format!("/api/tools/live-artifacts/list?projectId={project}"),
    ] {
        out.push(("GET", path));
    }
    for path in [
        format!("/api/runs/{run}/genui/confirm/respond"),
        format!("/api/projects/{project}/genui/prefill"),
        format!("/api/projects/{project}/genui/confirm/revoke"),
        format!("/api/routines/r1/runs/{run}/crystallize"),
        "/api/automation-proposals/p1/apply".to_owned(),
        "/api/automation-proposals/p1/reject".to_owned(),
        format!("/api/live-artifacts/a1/refresh?projectId={project}"),
        "/api/tools/live-artifacts/create".to_owned(),
        "/api/tools/live-artifacts/update".to_owned(),
        "/api/tools/live-artifacts/refresh".to_owned(),
    ] {
        out.push(("POST", path));
    }
    out
}

#[tokio::test]
async fn a_data_folder_from_before_the_removal_still_opens() {
    let keep = tempfile::tempdir().unwrap();
    let data = keep.path().join("data");

    // An earlier Contour made the project and ran one turn in it.
    let mut d = daemon_with(Options {
        data: Some(data.clone()),
        ..Options::default()
    })
    .await;
    write_mock(&d.mocks, "claude", &claude());
    let (project, conversation) = d.project().await;
    let res = d
        .post(
            &format!("/api/projects/{project}/files"),
            &json!({ "name": "index.html", "content": "<h1>Old page</h1>" }),
        )
        .await;
    assert_eq!(res.status(), 200);
    let run = d
        .start(json!({ "agentId": "claude", "projectId": project,
            "conversationId": conversation, "message": "go" }))
        .await
        .run_id;
    assert_eq!(end_of(&d.events(&run, None).await)["status"], "succeeded");
    d.stop_serving().await.unwrap();
    drop(d);

    // What the three removed parts left in it.
    let project_dir = data.join("projects").join(&project);
    let live = project_dir.join(".live-artifacts/a1");
    for (name, body) in [
        ("artifact.json", r#"{"id":"a1","title":"Sales board"}"#),
        ("template.html", "<p>Total: {{data.total}}</p>"),
        ("data.json", r#"{"total":1234}"#),
        ("index.html", "<p>Total: 1234</p>"),
        ("provenance.json", r#"{"sources":[]}"#),
        ("refreshes.jsonl", "{\"status\":\"succeeded\"}\n"),
    ] {
        write(&live.join(name), body);
    }
    old_genui_db(&data.join("genui.sqlite"), &project, &run);
    write(
        &data.join("automation-source-packets/packets.json"),
        r#"[{"id":"k1","routineId":"r1","runId":"x"}]"#,
    );
    write(
        &data.join("automation-proposals/proposals.json"),
        r#"[{"id":"p1","status":"pending","kind":"skill"}]"#,
    );
    let events = data.join("runs").join(&run).join("events.jsonl");
    old_genui_events(&events, &run);
    let plugin = data.join("plugins/old-plugin");
    write(
        &plugin.join("open-design.json"),
        &json!({
            "specVersion": "1.0.0", "name": "old-plugin", "title": "Old plugin",
            "version": "0.1.0", "description": "Made before the removal.",
            "compat": { "agentSkills": [{ "path": "./SKILL.md" }] },
            "od": {
                "kind": "scenario", "taskKind": "new-generation",
                "pipeline": { "stages": [
                    { "id": "build", "atoms": ["live-artifact"] },
                    { "id": "review", "atoms": ["critique-theater", "live-artifact"] }
                ] },
                "genui": { "surfaces": [{ "id": "confirm", "kind": "confirmation" }] },
                "capabilities": ["prompt:inject"]
            }
        })
        .to_string(),
    );
    write(
        &plugin.join("SKILL.md"),
        "---\nname: old-plugin\ndescription: Made before the removal.\n---\nDo it.\n",
    );
    let mut old = digests(&live);
    for dir in [
        data.join("automation-source-packets"),
        data.join("automation-proposals"),
        plugin.clone(),
    ] {
        old.extend(digests(&dir));
    }
    for file in [data.join("genui.sqlite"), events.clone()] {
        let sum = sha256(&file);
        old.insert(file, sum);
    }

    // This build starts on it.
    let d = daemon_with(Options {
        data: Some(data.clone()),
        ..Options::default()
    })
    .await;
    write_mock(&d.mocks, "claude", &claude());

    let list = d.get_json("/api/projects").await;
    assert!(
        list["projects"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["id"] == json!(project)),
        "{list}"
    );
    let get = |path: String| {
        let d = &d;
        async move {
            d.http
                .get(format!("{}{path}", d.base))
                .send()
                .await
                .unwrap()
        }
    };
    assert_eq!(get(format!("/api/projects/{project}")).await.status(), 200);
    let files = d.get_json(&format!("/api/projects/{project}/files")).await;
    assert!(!files.to_string().contains(".live-artifacts"), "{files}");

    // The old chat opens; the old run replays, its GenUI events as they were.
    let messages = d.settled_messages(&project, &conversation).await;
    assert!(!messages.is_empty());
    let replay = d.events(&run, None).await;
    assert!(
        replay.iter().any(|e| e.event == "genui_surface_request"),
        "{replay:?}"
    );
    assert_eq!(end_of(&replay)["status"], "succeeded");

    // Preview and export.
    let raw = get(format!("/api/projects/{project}/raw/index.html")).await;
    assert_eq!(raw.status(), 200);
    assert!(raw.text().await.unwrap().contains("Old page"));
    let html = d
        .post(
            &format!("/api/projects/{project}/export/html"),
            &json!({ "fileName": "index.html" }),
        )
        .await;
    assert_eq!(html.status(), 200);
    assert!(html.text().await.unwrap().contains("Old page"));
    let zip = get(format!("/api/projects/{project}/archive")).await;
    assert_eq!(zip.status(), 200);
    let zip = zip.bytes().await.unwrap();
    assert!(
        !zip.windows(b".live-artifacts".len())
            .any(|w| w == b".live-artifacts"),
        "the archive ships no live artifact"
    );

    // The project's reserved folder stays out of reach.
    let live_read = get(format!(
        "/api/projects/{project}/raw/.live-artifacts/a1/index.html"
    ))
    .await;
    assert_ne!(live_read.status(), 200);
    let live_read = get(format!(
        "/api/projects/{project}/files/.live-artifacts/a1/data.json"
    ))
    .await;
    assert_ne!(live_read.status(), 200);
    assert!(
        d.state
            .store
            .read_file(&project, ".live-artifacts/a1/data.json")
            .is_err()
    );
    let live_write = d
        .post(
            &format!("/api/projects/{project}/files"),
            &json!({ "name": ".live-artifacts/a1/data.json", "content": "{}" }),
        )
        .await;
    assert!(live_write.status().is_client_error(), "{live_write:?}");

    // Every removed route answers a JSON 404.
    for (method, path) in removed_routes(&project, &run) {
        let req = match method {
            "GET" => d.http.get(format!("{}{path}", d.base)),
            _ => d.http.post(format!("{}{path}", d.base)).json(&json!({})),
        };
        let res = req.send().await.unwrap();
        assert_eq!(res.status(), 404, "{method} {path}");
        let body: Value = res.json().await.unwrap();
        assert!(
            body["error"]["message"].is_string(),
            "{method} {path}: {body}"
        );
    }

    // The plugin that names the removed atom and surfaces still runs.
    let next = d
        .start(json!({ "agentId": "claude", "projectId": project,
            "conversationId": conversation, "message": "again", "pluginId": "old-plugin" }))
        .await
        .run_id;
    assert_eq!(end_of(&d.events(&next, None).await)["status"], "succeeded");

    // Not one old byte changed.
    for (path, sum) in &old {
        assert_eq!(&sha256(path), sum, "{}", path.display());
    }
}

/// A data folder from before keep rows (#602 PR 7a: `messages.keep_json`,
/// schema one version back): this build opens it, its chat lists as it
/// was, and a keep of a point of its old turn adds a row there.
#[tokio::test]
async fn a_chat_from_before_keep_rows_opens_and_takes_one() {
    let keep = tempfile::tempdir().unwrap();
    let data = keep.path().join("data");
    let writes_page = format!(
        r#"{PROBES}
IFS= read -r line
printf '<h1>New page</h1>' > index.html
printf '{{"type":"system","subtype":"init","session_id":"s","model":"mock"}}\n'
printf '{{"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn","usage":{{"input_tokens":1}}}}\n'
cat >/dev/null
"#
    );
    let mut d = daemon_with(Options {
        data: Some(data.clone()),
        ..Options::default()
    })
    .await;
    write_mock(&d.mocks, "claude", &writes_page);
    let (project, conversation) = d.project().await;
    let res = d
        .post(
            &format!("/api/projects/{project}/files"),
            &json!({ "name": "index.html", "content": "<h1>Old page</h1>" }),
        )
        .await;
    assert_eq!(res.status(), 200);
    let run = d
        .start(json!({ "agentId": "claude", "projectId": project,
            "conversationId": conversation, "message": "go" }))
        .await
        .run_id;
    assert_eq!(end_of(&d.events(&run, None).await)["status"], "succeeded");
    let before = d.settled_messages(&project, &conversation).await;
    d.stop_serving().await.unwrap();
    drop(d);
    let db = rusqlite::Connection::open(data.join("app.sqlite")).unwrap();
    db.execute_batch(&format!(
        "ALTER TABLE messages DROP COLUMN keep_json; PRAGMA user_version = {};",
        od_store::db::schema_version() - 1
    ))
    .unwrap();
    drop(db);

    let d = daemon_with(Options {
        data: Some(data.clone()),
        ..Options::default()
    })
    .await;
    assert_eq!(d.settled_messages(&project, &conversation).await, before);
    let res = d
        .post(
            &format!("/api/runs/{run}/keep?point={run}:before"),
            &json!({}),
        )
        .await;
    assert_eq!(res.status(), 200);
    let page = data.join("projects").join(&project).join("index.html");
    assert_eq!(std::fs::read_to_string(page).unwrap(), "<h1>Old page</h1>");
    let after = d.settled_messages(&project, &conversation).await;
    assert_eq!(after.len(), before.len() + 1);
    assert_eq!(after[..before.len()], before[..]);
    assert_eq!(after[before.len()]["role"], "keep");
    assert_eq!(after[before.len()]["keep"]["runId"], run.as_str());
}
