//! A data folder a beta.83 build left, naming agents and media providers
//! this build no longer has (PR 5 of the cleanup): the default agent
//! (`deepseek-harness`) with a model saved for `kilo`, an old chat answered
//! by `hermes`, a run of `mimo`, a routine of `kilo`, and media keys of
//! Tavily and Volcengine. Contour starts on it, the project lists and opens,
//! the old chat and run show their agent as stored, a run with the retired
//! agent is refused by name while another agent runs, the routine runs again
//! once its agent is changed, the media settings skip the retired keys, and
//! no old file changes.

#![allow(clippy::unwrap_used)] // tests fail loudly by design
#![cfg(unix)] // the mock agent is an `sh` script

use crate::common;

use common::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::Path;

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

fn sha256(path: &Path) -> String {
    Sha256::digest(std::fs::read(path).unwrap())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Rewrites a JSON file through `edit`.
fn edit_json(path: &Path, edit: impl FnOnce(&mut Value)) {
    let mut v: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    edit(&mut v);
    std::fs::write(path, v.to_string()).unwrap();
}

/// The newest run of `routine`, once it has a status other than running.
async fn last_routine_run(d: &Daemon, routine: &str) -> Value {
    for _ in 0..200 {
        let runs = d.get_json(&format!("/api/routines/{routine}/runs")).await;
        if let Some(run) = runs["runs"].as_array().unwrap().first()
            && run["status"] != "running"
        {
            return run.clone();
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("the routine's run never ended");
}

#[tokio::test]
async fn a_data_folder_naming_retired_agents_and_providers_still_opens() {
    let keep = tempfile::tempdir().unwrap();
    let data = keep.path().join("data");

    // An earlier Contour made the project, ran one turn and a routine.
    let mut d = daemon_with(Options {
        data: Some(data.clone()),
        ..Options::default()
    })
    .await;
    write_mock(&d.mocks, "claude", &claude());
    let (project, conversation) = d.project().await;
    let run = d
        .start(json!({ "agentId": "claude", "projectId": project,
            "conversationId": conversation, "message": "go" }))
        .await
        .run_id;
    assert_eq!(end_of(&d.events(&run, None).await)["status"], "succeeded");
    d.settled_messages(&project, &conversation).await;
    let res = d
        .post(
            "/api/routines",
            &json!({"name": "Nightly", "projectId": project, "agentId": "claude",
                    "prompt": "Refresh the page", "schedule": "0 3 * * *"}),
        )
        .await;
    assert_eq!(res.status(), 201);
    let routine = res.json::<Value>().await.unwrap()["routine"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let res = d
        .post(
            "/api/routines",
            &json!({"name": "Fresh", "targetMode": "create_each_run", "agentId": "claude",
                    "prompt": "Start over", "schedule": "0 4 * * *"}),
        )
        .await;
    assert_eq!(res.status(), 201);
    let each_run = res.json::<Value>().await.unwrap()["routine"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    d.stop_serving().await.unwrap();
    drop(d);

    // What beta.83 wrote when those agents and providers were chosen.
    let db = rusqlite::Connection::open(data.join("app.sqlite")).unwrap();
    db.execute(
        "UPDATE messages SET agent_id = 'hermes' WHERE role = 'assistant'",
        [],
    )
    .unwrap();
    db.execute("UPDATE agent_sessions SET agent_id = 'hermes'", [])
        .unwrap();
    drop(db);
    let db = rusqlite::Connection::open(data.join("automations.sqlite")).unwrap();
    db.execute("UPDATE routines SET agent_id = 'kilo'", [])
        .unwrap();
    drop(db);
    let state = data.join("runs").join(&run).join("state.json");
    edit_json(&state, |v| v["agentId"] = json!("mimo"));
    let app_config = data.join("app-config.json");
    if !app_config.exists() {
        std::fs::write(&app_config, "{}").unwrap();
    }
    edit_json(&app_config, |v| {
        v["agentId"] = json!("deepseek-harness");
        v["agentModels"] = json!({ "kilo": { "model": "kilo/auto" } });
    });
    let media_config = data.join("media-config.json");
    std::fs::write(
        &media_config,
        r#"{"providers":{"tavily":{"apiKey":"tvly-9999"},"volcengine":{"apiKey":"ark-8888","model":"m"}}}"#,
    )
    .unwrap();
    let events = data.join("runs").join(&run).join("events.jsonl");
    let old: Vec<(&Path, String)> = [
        app_config.as_path(),
        media_config.as_path(),
        state.as_path(),
        events.as_path(),
    ]
    .into_iter()
    .map(|p| (p, sha256(p)))
    .collect();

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
    let opened = d.http.get(format!("{}/api/projects/{project}", d.base));
    assert_eq!(opened.send().await.unwrap().status(), 200);

    // The config still names the retired agent: nothing swapped it.
    let config = d.get_json("/api/app-config").await;
    assert_eq!(config["agentId"], "deepseek-harness", "{config}");

    // The old chat and run show the agent they were made with, as text.
    let messages = d.settled_messages(&project, &conversation).await;
    assert!(
        messages.iter().any(|m| m["agentId"] == "hermes"),
        "{messages:?}"
    );
    let shown = d.get_json(&format!("/api/runs/{run}")).await;
    assert_eq!(shown["run"]["agentId"], "mimo", "{shown}");
    assert_eq!(end_of(&d.events(&run, None).await)["status"], "succeeded");

    // A run with the retired agent is refused by name; another agent runs.
    let res = d
        .post(
            "/api/runs",
            &json!({ "agentId": "deepseek-harness", "projectId": project,
                "conversationId": conversation, "message": "again" }),
        )
        .await;
    assert_eq!(res.status(), 400);
    let body: Value = res.json().await.unwrap();
    assert_eq!(body["error"]["code"], "AGENT_NOT_FOUND", "{body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("DeepSeek Harness is no longer supported"),
        "{body}"
    );
    let next = d
        .start(json!({ "agentId": "claude", "projectId": project,
            "conversationId": conversation, "message": "again" }))
        .await
        .run_id;
    assert_eq!(end_of(&d.events(&next, None).await)["status"], "succeeded");

    // The routines show their agent. A run of either fails by name before
    // it makes a conversation (reuse) or a project (one per run): runs on
    // schedule leave nothing behind.
    let conversations = format!("/api/projects/{project}/conversations");
    let count = |v: Value, key: &str| v[key].as_array().unwrap().len();
    let convs_before = count(d.get_json(&conversations).await, "conversations");
    let projects_before = count(d.get_json("/api/projects").await, "projects");
    for id in [&routine, &each_run] {
        let shown = d.get_json(&format!("/api/routines/{id}")).await;
        assert_eq!(shown["routine"]["agentId"], "kilo", "{shown}");
        for _ in 0..2 {
            let res = d.post(&format!("/api/routines/{id}/run"), &json!({})).await;
            assert_eq!(res.status(), 202);
            let failed = last_routine_run(&d, id).await;
            assert_eq!(failed["status"], "failed", "{failed}");
            assert!(
                failed.to_string().contains("Kilo is no longer supported"),
                "{failed}"
            );
        }
    }
    assert_eq!(
        count(d.get_json(&conversations).await, "conversations"),
        convs_before
    );
    assert_eq!(
        count(d.get_json("/api/projects").await, "projects"),
        projects_before
    );
    // Once its agent is changed, the routine runs again.
    let res = d
        .http
        .patch(format!("{}/api/routines/{routine}", d.base))
        .json(&json!({ "agentId": "claude" }))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let res = d
        .post(&format!("/api/routines/{routine}/run"), &json!({}))
        .await;
    assert_eq!(res.status(), 202);
    let run = res.json::<Value>().await.unwrap()["run"]["runId"].clone();
    let done = last_routine_run(&d, &routine).await;
    assert_eq!(
        (&done["runId"], &done["status"]),
        (&run, &json!("succeeded")),
        "{done}"
    );

    // Media settings skip the retired providers' keys; research is gone.
    let media = d.get_json("/api/media/config").await;
    assert!(media["providers"].get("tavily").is_none(), "{media}");
    assert!(media["providers"].get("volcengine").is_none(), "{media}");
    let res = d
        .post("/api/research/search", &json!({ "query": "tea" }))
        .await;
    assert_eq!(res.status(), 404);

    // Not one old byte changed.
    for (path, sum) in &old {
        assert_eq!(&sha256(path), sum, "{}", path.display());
    }
}
