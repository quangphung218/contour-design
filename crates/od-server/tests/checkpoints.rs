//! "Undo this turn" (#525) through the real daemon and a mock `claude`
//! that changes the project as a turn of an agent would: `index.html` and
//! `styles.css` modified, `img/hero.png` added, `old.html` deleted.

#![cfg(unix)] // the mock agent is a `sh` script

use crate::common;

use common::{Daemon, PARENT_ALIVE, PROBES, daemon, write_mock};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const HERO: &[u8] = b"\x89PNG\r\n\x1a\nhero";

/// The turn of the issue; with `hold`, it waits for `<mocks>/go` before it
/// ends (so the app can write meanwhile).
fn turn_claude(mocks: &Path, hold: bool) -> String {
    let wait = if hold {
        format!(
            r#"while [ ! -f "{m}/go" ]; do {PARENT_ALIVE}; sleep 0.05; done"#,
            m = mocks.display()
        )
    } else {
        String::new()
    };
    format!(
        r#"{PROBES}
IFS= read -r line
printf '<p>after</p>' > index.html
printf 'body{{color:red}}' > styles.css
mkdir -p img
printf '\211PNG\r\n\032\nhero' > img/hero.png
rm -f old.html
: > "{m}/wrote"
printf '{{"type":"system","subtype":"init","session_id":"s","model":"mock"}}\n'
{wait}
printf '{{"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn","usage":{{"input_tokens":1}}}}\n'
cat >/dev/null
"#,
        m = mocks.display()
    )
}

fn project_dir(d: &Daemon, id: &str) -> PathBuf {
    let project = d.state.store.get_project(id).unwrap();
    d.state.store.project_root(&project).unwrap().dir
}

fn seed(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("index.html"), "<p>before</p>").unwrap();
    std::fs::write(dir.join("styles.css"), "body{}").unwrap();
    std::fs::write(dir.join("old.html"), "<p>old</p>").unwrap();
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < deadline, "never: {what}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// Runs the turn in `project` to its end; returns its run id.
async fn run_turn(d: &Daemon, project: &str, conversation: &str) -> String {
    let run = d
        .start(json!({"agentId": "claude", "projectId": project,
                      "conversationId": conversation, "message": "restyle"}))
        .await;
    d.events(&run.run_id, None).await;
    d.settled_messages(project, conversation).await;
    run.run_id
}

async fn post(d: &Daemon, path: &str) -> (u16, Value) {
    let res = d.post(path, &json!({})).await;
    let status = res.status().as_u16();
    (status, res.json().await.unwrap_or(Value::Null))
}

fn trashed(d: &Daemon) -> Vec<Vec<u8>> {
    fn all(dir: &Path, out: &mut Vec<Vec<u8>>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                all(&path, out);
            } else if let Ok(bytes) = std::fs::read(&path) {
                out.push(bytes);
            }
        }
    }
    let mut out = Vec::new();
    all(&d.data.join(od_store::TEST_TRASH), &mut out);
    out
}

/// Criteria 1, 2 and 4 over HTTP: the turn's checkpoint lists its four
/// changes; Undo puts them back byte for byte (`hero.png` in the trash,
/// `old.html` back) and leaves a `restore` version on each page; Redo puts
/// the turn again.
#[tokio::test]
async fn a_turn_is_undone_and_redone_over_http() {
    let d = daemon().await;
    write_mock(&d.mocks, "claude", &turn_claude(&d.mocks, false));
    let (project, conversation) = d.project().await;
    let dir = project_dir(&d, &project);
    seed(&dir);
    let run = run_turn(&d, &project, &conversation).await;

    let cp = d.get_json(&format!("/api/runs/{run}/checkpoint")).await;
    assert_eq!(cp["state"], "done", "{cp}");
    let changes: Vec<(String, String)> = cp["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["path"].as_str().unwrap().to_owned(),
                c["kind"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        changes,
        [
            ("img/hero.png", "added"),
            ("index.html", "modified"),
            ("old.html", "deleted"),
            ("styles.css", "modified"),
        ]
        .map(|(p, k)| (p.to_owned(), k.to_owned()))
    );

    let (status, undone) = post(&d, &format!("/api/runs/{run}/undo")).await;
    assert_eq!(status, 200, "{undone}");
    assert_eq!(undone["state"], "undone");
    assert_eq!(undone["skipped"], json!([]));
    assert_eq!(
        std::fs::read(dir.join("index.html")).unwrap(),
        b"<p>before</p>"
    );
    assert_eq!(std::fs::read(dir.join("styles.css")).unwrap(), b"body{}");
    assert_eq!(std::fs::read(dir.join("old.html")).unwrap(), b"<p>old</p>");
    assert!(!dir.join("img/hero.png").exists());
    assert!(
        trashed(&d).iter().any(|b| b == HERO),
        "hero.png in the trash"
    );
    for page in ["index.html", "old.html"] {
        let body = d
            .get_json(&format!("/api/projects/{project}/files/{page}/versions"))
            .await;
        let sources: Vec<&str> = body["versions"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v["source"].as_str())
            .collect();
        assert!(sources.contains(&"restore"), "{page}: {body}");
    }

    let (status, redone) = post(&d, &format!("/api/runs/{run}/redo")).await;
    assert_eq!(status, 200, "{redone}");
    assert_eq!(redone["state"], "done");
    assert_eq!(
        std::fs::read(dir.join("index.html")).unwrap(),
        b"<p>after</p>"
    );
    assert_eq!(std::fs::read(dir.join("img/hero.png")).unwrap(), HERO);
    assert!(!dir.join("old.html").exists());
    let (status, again) = post(&d, &format!("/api/runs/{run}/redo")).await;
    assert_eq!(status, 409, "{again}");
    assert_eq!(again["error"]["code"], "TURN_NOT_UNDOABLE");
    assert_eq!(again["error"]["params"]["reason"], "state");
}

/// #569 over HTTP: a redo whose every file changed since the undo puts
/// nothing back: 409 `TURN_NOT_UNDOABLE`, reason `changed_since`, and the
/// turn stays undone (Redo, never "Undo this turn").
#[tokio::test]
async fn a_redo_that_redoes_nothing_is_refused_and_stays_undone() {
    let d = daemon().await;
    write_mock(&d.mocks, "claude", &turn_claude(&d.mocks, false));
    let (project, conversation) = d.project().await;
    let dir = project_dir(&d, &project);
    seed(&dir);
    let run = run_turn(&d, &project, &conversation).await;
    let (status, undone) = post(&d, &format!("/api/runs/{run}/undo")).await;
    assert_eq!(status, 200, "{undone}");
    for name in ["index.html", "styles.css", "old.html", "img/hero.png"] {
        std::fs::create_dir_all(dir.join(name).parent().unwrap()).unwrap();
        std::fs::write(dir.join(name), "later").unwrap();
    }
    let (status, again) = post(&d, &format!("/api/runs/{run}/redo")).await;
    assert_eq!(status, 409, "{again}");
    assert_eq!(again["error"]["code"], "TURN_NOT_UNDOABLE");
    assert_eq!(again["error"]["params"]["reason"], "changed_since");
    let cp = d.get_json(&format!("/api/runs/{run}/checkpoint")).await;
    assert_eq!(cp["state"], "undone", "{cp}");
    assert_eq!(std::fs::read(dir.join("index.html")).unwrap(), b"later");
}

/// Criterion 3 over HTTP: a file edited after the turn is listed, the rest
/// undone.
#[tokio::test]
async fn a_file_edited_after_the_turn_is_skipped() {
    let d = daemon().await;
    write_mock(&d.mocks, "claude", &turn_claude(&d.mocks, false));
    let (project, conversation) = d.project().await;
    let dir = project_dir(&d, &project);
    seed(&dir);
    let run = run_turn(&d, &project, &conversation).await;
    std::fs::write(dir.join("styles.css"), "body{color:blue}").unwrap();
    let (status, undone) = post(&d, &format!("/api/runs/{run}/undo")).await;
    assert_eq!(status, 200, "{undone}");
    assert_eq!(
        undone["skipped"],
        json!([{"path": "styles.css", "reason": "changed_since"}])
    );
    assert_eq!(
        std::fs::read(dir.join("styles.css")).unwrap(),
        b"body{color:blue}"
    );
    assert_eq!(
        std::fs::read(dir.join("index.html")).unwrap(),
        b"<p>before</p>"
    );
}

/// An upload while the turn goes is the user's: never undone (sent to the
/// trash), listed as written by the app; and an undo while a run of the
/// project goes is refused with nothing changed. A turn with nothing else
/// to put back is refused (`skipped`, #565): it stays done.
#[tokio::test]
async fn an_upload_during_the_turn_is_not_undone() {
    let d = daemon().await;
    write_mock(&d.mocks, "claude", &turn_claude(&d.mocks, true));
    let (project, conversation) = d.project().await;
    let dir = project_dir(&d, &project);
    seed(&dir);
    let first = run_turn_held(&d, &project, &conversation, |_| async {}).await;
    std::fs::remove_file(d.mocks.join("go")).unwrap();
    std::fs::remove_file(d.mocks.join("wrote")).unwrap();
    // The second turn: an upload lands while it goes, and an undo of the
    // first is refused meanwhile.
    let second = run_turn_held(&d, &project, &conversation, |d| {
        let (d, project, first) = (d, project.clone(), first.clone());
        async move {
            let (status, body) = post(d, &format!("/api/runs/{first}/undo")).await;
            assert_eq!(status, 409, "{body}");
            assert_eq!(body["error"]["params"]["reason"], "running");
            upload(d, &project, "photo.png").await;
        }
    })
    .await;
    let cp = d.get_json(&format!("/api/runs/{second}/checkpoint")).await;
    let photo = cp["changes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["path"] == "photo.png")
        .cloned()
        .unwrap_or_else(|| panic!("no photo.png in {cp}"));
    assert_eq!(photo["appWritten"], true, "{cp}");
    let (status, refused) = post(&d, &format!("/api/runs/{second}/undo")).await;
    assert_eq!(status, 409, "{refused}");
    assert_eq!(refused["error"]["params"]["reason"], "skipped");
    let cp = d.get_json(&format!("/api/runs/{second}/checkpoint")).await;
    assert_eq!(cp["state"], "done", "{cp}");
    assert_eq!(
        cp["skipped"],
        json!([{"path": "photo.png", "reason": "written_by_app"}])
    );
    assert_eq!(std::fs::read(dir.join("photo.png")).unwrap(), b"PNGDATA");
}

async fn upload(d: &Daemon, project: &str, name: &str) {
    const BOUNDARY: &str = "XBOUNDARY";
    let body = format!(
        "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: image/png\r\n\r\nPNGDATA\r\n--{BOUNDARY}--\r\n"
    );
    let res = d
        .http
        .post(format!("{}/api/projects/{project}/upload", d.base))
        .header(
            "content-type",
            format!("multipart/form-data; boundary={BOUNDARY}"),
        )
        .body(body)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 200);
}

/// A turn of the holding mock: `meanwhile` runs once the agent wrote, then
/// the turn ends.
async fn run_turn_held<'a, F, Fut>(
    d: &'a Daemon,
    project: &str,
    conversation: &str,
    meanwhile: F,
) -> String
where
    F: FnOnce(&'a Daemon) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let run = d
        .start(json!({"agentId": "claude", "projectId": project,
                      "conversationId": conversation, "message": "restyle"}))
        .await;
    let wrote = d.mocks.join("wrote");
    until("the agent wrote", || wrote.exists()).await;
    meanwhile(d).await;
    std::fs::write(d.mocks.join("go"), "").unwrap();
    d.events(&run.run_id, None).await;
    d.settled_messages(project, conversation).await;
    run.run_id
}

/// Criterion 5: the checkpoint store is in the data folder (#565), never
/// in the project's, so in no ZIP and no standalone page, and Duplicate
/// leaves it behind.
#[tokio::test]
async fn checkpoints_are_not_copied_or_exported() {
    let d = daemon().await;
    write_mock(&d.mocks, "claude", &turn_claude(&d.mocks, false));
    let (project, conversation) = d.project().await;
    let dir = project_dir(&d, &project);
    seed(&dir);
    run_turn(&d, &project, &conversation).await;
    assert!(
        d.data
            .join("checkpoints")
            .join(&project)
            .join("objects")
            .is_dir()
    );
    assert!(!dir.join(".checkpoints").exists());
    // A page that points into it: its bytes are never inlined.
    std::fs::write(
        dir.join("index.html"),
        r#"<link rel="stylesheet" href=".checkpoints/baseline.json"><p>x</p>"#,
    )
    .unwrap();
    let bytes = d
        .http
        .get(format!("{}/api/projects/{project}/archive", d.base))
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    let names: Vec<String> = zip::ZipArchive::new(std::io::Cursor::new(&bytes[..]))
        .unwrap()
        .file_names()
        .map(|n| n.unwrap().into_owned())
        .collect();
    assert!(!names.is_empty());
    assert!(
        names.iter().all(|n| !n.contains(".checkpoints")),
        "{names:?}"
    );
    let res = d
        .post(
            &format!("/api/projects/{project}/export/html"),
            &json!({"fileName": "index.html"}),
        )
        .await;
    let page = res.text().await.unwrap();
    assert!(!page.contains("takenAtNs"), "the baseline was inlined");
    let res = d
        .post(&format!("/api/projects/{project}/duplicate"), &json!({}))
        .await;
    let copy: Value = res.json().await.unwrap();
    let copy_dir = project_dir(&d, copy["project"]["id"].as_str().unwrap());
    assert!(copy_dir.join("styles.css").is_file());
    assert!(!copy_dir.join(".checkpoints").exists());
}

/// Criterion 7: a project opened from a folder (not managed).
#[tokio::test]
async fn a_folder_project_is_undone_too() {
    let d = daemon().await;
    write_mock(&d.mocks, "claude", &turn_claude(&d.mocks, false));
    let folder = d.tmp.path().join("site");
    seed(&folder);
    let (made, conversation) = d
        .state
        .store
        .create_project(od_contracts::CreateProjectRequest {
            name: "Site".to_owned(),
            metadata: Some(od_contracts::ProjectMetadata {
                base_dir: Some(folder.to_string_lossy().into_owned()),
                imported_from: Some("folder".to_owned()),
                ..od_contracts::ProjectMetadata::default()
            }),
            ..od_contracts::CreateProjectRequest::default()
        })
        .unwrap();
    let project = made.id;
    assert_eq!(project_dir(&d, &project), folder);
    let run = run_turn(&d, &project, &conversation).await;
    let (status, undone) = post(&d, &format!("/api/runs/{run}/undo")).await;
    assert_eq!(status, 200, "{undone}");
    assert_eq!(undone["skipped"], json!([]));
    assert_eq!(
        std::fs::read(folder.join("old.html")).unwrap(),
        b"<p>old</p>"
    );
    assert!(!folder.join("img/hero.png").exists());
}

/// A run with no checkpoint is a 404; a GET writes nothing.
#[tokio::test]
async fn an_unknown_run_has_no_checkpoint() {
    let d = daemon().await;
    let res = d
        .http
        .get(format!("{}/api/runs/nope/checkpoint", d.base))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 200);
    assert_eq!(
        res.json::<serde_json::Value>().await.unwrap(),
        serde_json::Value::Null
    );
    let (status, _) = post(&d, "/api/runs/nope/undo").await;
    assert_eq!(status, 404);
}

/// A fake OpenAI Images endpoint: every prompt gets the same small PNG.
async fn fake_images() -> String {
    use axum::response::IntoResponse;
    use axum::routing::post;
    use base64::Engine;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = axum::Router::new().route(
        "/v1/images/generations",
        post(|| async {
            let png = od_export::image::solid_png(2, 2, [9, 9, 9]).unwrap();
            let b64 = base64::engine::general_purpose::STANDARD.encode(png);
            axum::Json(json!({ "data": [{ "b64_json": b64 }] })).into_response()
        }),
    );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    base
}

/// The image an agent makes with the media tool in its turn (its run's
/// token: the tool route, or a media task as `od media` sends it) is that
/// turn's: listed as the agent's, and Undo sends it to the trash (#525).
#[tokio::test]
async fn an_image_the_agent_generates_in_its_turn_is_undone() {
    let d = daemon().await;
    let base = fake_images().await;
    let res = d
        .http
        .put(format!("{}/api/media/config", d.base))
        .json(&json!({"providers": {"openai": {"apiKey": "sk-test-1", "baseUrl": format!("{base}/v1")}}}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let body =
        r#"{"surface":"image","model":"gpt-image-1","prompt":"a red square","output":"OUT"}"#;
    let mock = format!(
        r#"{PROBES}
IFS= read -r line
curl -s -X POST "$OD_DAEMON_URL/api/tools/media/generate" -H "authorization: Bearer $OD_TOOL_TOKEN" -H 'content-type: application/json' -d '{tool}' >/dev/null
curl -s -X POST "$OD_DAEMON_URL/api/projects/$OD_PROJECT_ID/media/tasks" -H "authorization: Bearer $OD_TOOL_TOKEN" -H 'content-type: application/json' -d '{task}' >/dev/null
n=0; while [ ! -f img/task.png ] && [ $n -lt 400 ]; do {PARENT_ALIVE}; sleep 0.05; n=$((n+1)); done
printf '{{"type":"system","subtype":"init","session_id":"s","model":"mock"}}\n'
printf '{{"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn","usage":{{"input_tokens":1}}}}\n'
cat >/dev/null
"#,
        tool = body.replace("OUT", "img/gen.png"),
        task = body.replace("OUT", "img/task.png"),
    );
    write_mock(&d.mocks, "claude", &mock);
    let (project, conversation) = d.project().await;
    let dir = project_dir(&d, &project);
    std::fs::create_dir_all(&dir).unwrap();
    let run = run_turn(&d, &project, &conversation).await;
    let png = std::fs::read(dir.join("img/gen.png")).expect("the tool wrote its image");
    assert!(
        dir.join("img/task.png").is_file(),
        "the task wrote its image"
    );

    let cp = d.get_json(&format!("/api/runs/{run}/checkpoint")).await;
    let changes: Vec<(String, bool)> = cp["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["path"].as_str().unwrap().to_owned(),
                c["appWritten"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        changes,
        vec![
            ("img/gen.png".to_owned(), false),
            ("img/task.png".to_owned(), false)
        ],
        "{cp}"
    );
    let (status, undone) = post(&d, &format!("/api/runs/{run}/undo")).await;
    assert_eq!(status, 200, "{undone}");
    assert!(!dir.join("img/gen.png").exists());
    assert!(!dir.join("img/task.png").exists());
    assert!(trashed(&d).contains(&png));
}

/// The file routes take a write as the turn's only with its own run's
/// token: the agent's write and delete (MCP `write_file`, `delete_file`,
/// `od files write`) are undone; one with no token, another run's,
/// another project's or a token revoked is the app's, and none is refused.
#[tokio::test]
async fn the_file_routes_take_a_write_as_the_turns_only_with_its_token() {
    let d = daemon().await;
    let mock = format!(
        r#"{PROBES}
IFS= read -r line
curl -s -f -X POST "$OD_DAEMON_URL/api/projects/$OD_PROJECT_ID/files" -H "authorization: Bearer $OD_TOOL_TOKEN" -H 'content-type: application/json' -d '{{"name":"agent.css","content":"a{{}}"}}' >/dev/null || exit 3
curl -s -f -X DELETE "$OD_DAEMON_URL/api/projects/$OD_PROJECT_ID/files/old.html" -H "authorization: Bearer $OD_TOOL_TOKEN" >/dev/null || exit 4
: > "{m}/wrote"
printf '{{"type":"system","subtype":"init","session_id":"s","model":"mock"}}\n'
while [ ! -f "{m}/go" ]; do {PARENT_ALIVE}; sleep 0.05; done
printf '{{"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn","usage":{{"input_tokens":1}}}}\n'
cat >/dev/null
"#,
        m = d.mocks.display()
    );
    write_mock(&d.mocks, "claude", &mock);
    let (project, conversation) = d.project().await;
    let dir = project_dir(&d, &project);
    seed(&dir);
    let started = d
        .start(json!({"agentId": "claude", "projectId": project,
                      "conversationId": conversation, "message": "go"}))
        .await;
    let mocks = d.mocks.clone();
    until("the agent wrote", || mocks.join("wrote").exists()).await;
    let tokens = &d.state.runs.tokens;
    let same = tokens.issue("another-run", Some(&project), Duration::ZERO);
    let other = tokens.issue("other-run", Some("another-project"), Duration::ZERO);
    let gone = tokens.issue("gone-run", Some(&project), Duration::ZERO);
    tokens.revoke_run("gone-run");
    for (name, token) in [
        ("none.css", None),
        ("same.css", Some(&same)),
        ("other.css", Some(&other)),
        ("gone.css", Some(&gone)),
    ] {
        let mut req = d
            .http
            .post(format!("{}/api/projects/{project}/files", d.base))
            .json(&json!({"name": name, "content": "x{}"}));
        if let Some(token) = token {
            req = req.bearer_auth(token);
        }
        let res = req.send().await.unwrap();
        assert_eq!(res.status(), 200, "{name}");
    }
    std::fs::write(d.mocks.join("go"), "").unwrap();
    d.events(&started.run_id, None).await;
    d.settled_messages(&project, &conversation).await;
    let run = started.run_id;

    let cp = d.get_json(&format!("/api/runs/{run}/checkpoint")).await;
    let changes: Vec<(String, bool)> = cp["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["path"].as_str().unwrap().to_owned(),
                c["appWritten"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        changes,
        vec![
            ("agent.css".to_owned(), false),
            ("gone.css".to_owned(), true),
            ("none.css".to_owned(), true),
            ("old.html".to_owned(), false),
            ("other.css".to_owned(), true),
            ("same.css".to_owned(), true),
        ],
        "{cp}"
    );
    let (status, undone) = post(&d, &format!("/api/runs/{run}/undo")).await;
    assert_eq!(status, 200, "{undone}");
    assert!(!dir.join("agent.css").exists());
    assert_eq!(
        std::fs::read(dir.join("old.html")).unwrap(),
        b"<p>old</p>",
        "the file the agent deleted through the daemon is back"
    );
    for kept in ["none.css", "same.css", "other.css", "gone.css"] {
        assert!(dir.join(kept).is_file(), "{kept}");
    }
}

/// A media task sent with no token is the app's even when its body names
/// the turn's run as `agentRunByToken`: the field is the daemon's, set
/// only from a run's own token, never taken from the body (#525).
#[tokio::test]
async fn a_media_task_that_names_a_run_in_its_body_is_the_apps() {
    let d = daemon().await;
    let base = fake_images().await;
    let res = d
        .http
        .put(format!("{}/api/media/config", d.base))
        .json(&json!({"providers": {"openai": {"apiKey": "sk-test-1", "baseUrl": format!("{base}/v1")}}}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    write_mock(&d.mocks, "claude", &turn_claude(&d.mocks, true));
    let (project, conversation) = d.project().await;
    let dir = project_dir(&d, &project);
    seed(&dir);
    let started = d
        .start(json!({"agentId": "claude", "projectId": project,
                      "conversationId": conversation, "message": "go"}))
        .await;
    let mocks = d.mocks.clone();
    until("the agent wrote", || mocks.join("wrote").exists()).await;
    let run = started.run_id;
    let res = d
        .http
        .post(format!("{}/api/projects/{project}/media/tasks", d.base))
        .json(
            &json!({"surface": "image", "model": "gpt-image-1", "prompt": "a red square",
                      "output": "img/forged.png", "agentRunByToken": run}),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 202);
    let forged = dir.join("img/forged.png");
    until("the task wrote its image", || forged.is_file()).await;
    std::fs::write(d.mocks.join("go"), "").unwrap();
    d.events(&run, None).await;
    d.settled_messages(&project, &conversation).await;

    let cp = d.get_json(&format!("/api/runs/{run}/checkpoint")).await;
    let forged_change = cp["changes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["path"] == "img/forged.png")
        .cloned();
    assert_eq!(
        forged_change.map(|c| c["appWritten"].clone()),
        Some(Value::Bool(true)),
        "{cp}"
    );
    let (status, undone) = post(&d, &format!("/api/runs/{run}/undo")).await;
    assert_eq!(status, 200, "{undone}");
    assert!(forged.is_file(), "the app's image stays after Undo");
    assert!(!dir.join("img/hero.png").exists(), "the agent's goes");
}

/// Compare (#599) over HTTP: each side of a file the turn changed, a page
/// with the compare script, an image's bytes, no file where there was
/// none; `changed=1` marks a file edited since. Only reads.
#[tokio::test]
async fn compare_reads_each_side_of_a_turn() {
    let d = daemon().await;
    write_mock(&d.mocks, "claude", &turn_claude(&d.mocks, false));
    let (project, conversation) = d.project().await;
    let dir = project_dir(&d, &project);
    seed(&dir);
    let run = run_turn(&d, &project, &conversation).await;
    std::fs::write(dir.join("styles.css"), "body{color:blue}").unwrap();
    let side = |path: &str, side: &str, extra: &str| {
        format!("/api/runs/{run}/checkpoint/file?path={path}&side={side}{extra}")
    };
    let status = |path: String| {
        let url = format!("{}{path}", d.base);
        let http = d.http.clone();
        async move { http.get(url).send().await.unwrap() }
    };

    let before = d.get_json(&side("index.html", "before", "")).await;
    assert_eq!(before["status"], "present", "{before}");
    assert_eq!(before["content"], "<p>before</p>");
    assert_eq!(before["bridged"], false);
    let after = d.get_json(&side("index.html", "after", "&compare=1")).await;
    assert_eq!(after["bridged"], true, "{after}");
    assert!(after["content"].as_str().unwrap().contains("<p>after</p>"));
    let added = d.get_json(&side("img/hero.png", "before", "")).await;
    assert_eq!(added["status"], "absent", "{added}");
    let deleted = d.get_json(&side("old.html", "after", "")).await;
    assert_eq!(deleted["status"], "absent", "{deleted}");

    let hero = status(side("img/hero.png", "after", "&raw=1")).await;
    assert_eq!(hero.status().as_u16(), 200);
    assert_eq!(hero.headers()["content-type"], "image/png");
    assert_eq!(hero.headers()["x-content-type-options"], "nosniff");
    assert!(hero.headers().contains_key("content-security-policy"));
    assert_eq!(&hero.bytes().await.unwrap()[..], HERO);
    let none = status(side("img/hero.png", "before", "&raw=1")).await;
    assert_eq!(none.status().as_u16(), 404);
    let other = status(side("other.html", "after", "")).await;
    assert_eq!(other.status().as_u16(), 404);

    let plain = d.get_json(&format!("/api/runs/{run}/checkpoint")).await;
    assert!(
        plain["changes"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["changedSince"] == false),
        "{plain}"
    );
    let cp = d
        .get_json(&format!("/api/runs/{run}/checkpoint?changed=1"))
        .await;
    let marked: Vec<&str> = cp["changes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["changedSince"] == true)
        .map(|c| c["path"].as_str().unwrap())
        .collect();
    assert_eq!(marked, ["styles.css"], "{cp}");
    // The Source tab: the page's line diff from before to after; a page
    // deleted is all removed; a path the turn never touched and no file
    // is a 404.
    let diff = |path: &str| format!("/api/runs/{run}/checkpoint/diff?path={path}");
    let page = d.get_json(&diff("index.html")).await;
    assert_eq!(
        (page["added"].as_u64(), page["removed"].as_u64()),
        (Some(1), Some(1)),
        "{page}"
    );
    let kinds: Vec<&str> = page["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["removed", "added"], "{page}");
    let gone = d.get_json(&diff("old.html")).await;
    assert_eq!(gone["added"], 0, "{gone}");
    assert!(gone["removed"].as_u64().unwrap() >= 1, "{gone}");
    assert_eq!(status(diff("other.html")).await.status().as_u16(), 404);
    // Reading changed nothing.
    assert_eq!(
        std::fs::read(dir.join("styles.css")).unwrap(),
        b"body{color:blue}"
    );
    assert_eq!(
        std::fs::read(dir.join("index.html")).unwrap(),
        b"<p>after</p>"
    );
}

/// One request to the daemon's router with `uri` exactly as written (no
/// client folds `..` or `%2e`), and an `Origin` header when given.
async fn raw_get(
    d: &Daemon,
    uri: &str,
    origin: Option<&str>,
) -> (u16, axum::http::HeaderMap, Vec<u8>) {
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    let mut req = axum::http::Request::get(uri);
    if let Some(origin) = origin {
        req = req.header("origin", origin);
    }
    let res = od_server::router(d.state.clone())
        .oneshot(req.body(axum::body::Body::empty()).unwrap())
        .await
        .unwrap();
    let status = res.status().as_u16();
    let headers = res.headers().clone();
    let body = res.into_body().collect().await.unwrap().to_bytes().to_vec();
    (status, headers, body)
}

/// #602: Compare's frame loads its page from `frameUrl`, and the files the
/// page loads beside it as that side has them: a file the turn changed
/// from its checkpoint (not the project's now), any other from the
/// project; a side with none is a 404. Every answer has the preview CSP,
/// `nosniff` and `no-store`, and only the frame's null origin may read it
/// through its scope.
#[tokio::test]
async fn compare_frames_load_their_files_as_each_side_has_them() {
    let d = daemon().await;
    write_mock(&d.mocks, "claude", &turn_claude(&d.mocks, false));
    let (project, conversation) = d.project().await;
    let dir = project_dir(&d, &project);
    seed(&dir);
    std::fs::write(dir.join("logo.svg"), "<svg/>").unwrap();
    let run = run_turn(&d, &project, &conversation).await;
    // Changed after the turn: the frames still show the turn's sides.
    std::fs::write(dir.join("styles.css"), "body{color:blue}").unwrap();

    let side =
        |s: &str| format!("/api/runs/{run}/checkpoint/file?path=index.html&side={s}&compare=1");
    let after = d.get_json(&side("after")).await;
    let url = after["frameUrl"].as_str().unwrap().to_owned();
    let prefix = format!("/api/runs/{run}/checkpoint/after/");
    assert!(
        url.starts_with(&prefix) && url.ends_with("/index.html?compare=1"),
        "{url}"
    );
    let scope = url[prefix.len()..].split('/').next().unwrap().to_owned();
    let before = d.get_json(&side("before")).await;
    let before_url = before["frameUrl"].as_str().unwrap().to_owned();
    // Only a page's compare read gets one.
    let plain = d
        .get_json(&format!(
            "/api/runs/{run}/checkpoint/file?path=index.html&side=after"
        ))
        .await;
    assert!(plain.get("frameUrl").is_none(), "{plain}");
    let gone = d
        .get_json(&format!(
            "/api/runs/{run}/checkpoint/file?path=old.html&side=after&compare=1"
        ))
        .await;
    assert!(gone.get("frameUrl").is_none(), "{gone}");

    let (status, headers, body) = raw_get(&d, &url, None).await;
    assert_eq!(status, 200);
    let page = String::from_utf8(body).unwrap();
    assert!(
        page.contains("<p>after</p>") && page.contains("data-od-compare"),
        "{page}"
    );
    assert_eq!(headers["content-type"], "text/html; charset=utf-8");
    assert_eq!(headers["content-security-policy"], od_preview::PREVIEW_CSP);
    assert_eq!(headers["x-content-type-options"], "nosniff");
    assert_eq!(headers["cache-control"], "no-store");
    let (_, _, body) = raw_get(&d, &before_url, None).await;
    assert!(String::from_utf8(body).unwrap().contains("<p>before</p>"));

    let file = |s: &str, path: &str| format!("/api/runs/{run}/checkpoint/{s}/{scope}/{path}");
    for (s, path, want) in [
        ("before", "styles.css", &b"body{}"[..]),
        ("after", "styles.css", b"body{color:red}"),
        ("after", "img/hero.png", HERO),
        // Not changed by the turn: the project's file, on both sides.
        ("before", "logo.svg", b"<svg/>"),
        ("after", "logo.svg", b"<svg/>"),
    ] {
        let (status, headers, body) = raw_get(&d, &file(s, path), None).await;
        assert_eq!(status, 200, "{s} {path}");
        assert_eq!(body, want, "{s} {path}");
        assert_eq!(
            headers["content-security-policy"],
            od_preview::PREVIEW_CSP,
            "{s} {path}"
        );
        assert_eq!(headers["x-content-type-options"], "nosniff", "{s} {path}");
        assert_eq!(headers["cache-control"], "no-store", "{s} {path}");
        assert!(
            !headers.contains_key("access-control-allow-origin"),
            "{s} {path}"
        );
        assert!(!headers.contains_key("etag"), "{s} {path}");
    }
    assert_eq!(
        raw_get(&d, &file("after", "styles.css"), None).await.1["content-type"],
        "text/css; charset=utf-8"
    );
    // A file the turn did not change is read whole, whatever validators or
    // range the request sends: the frame has no cache of its own.
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    let req = axum::http::Request::get(file("after", "logo.svg"))
        .header("if-none-match", "*")
        .header("if-modified-since", "Thu, 01 Jan 2099 00:00:00 GMT")
        .header("range", "bytes=0-1")
        .header("if-range", "*")
        .body(axum::body::Body::empty())
        .unwrap();
    let res = od_server::router(d.state.clone())
        .oneshot(req)
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 200);
    assert!(!res.headers().contains_key("content-range"));
    let body = res.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&body[..], b"<svg/>");
    // A side with no file: added by the turn, deleted by it, never there.
    for (s, path) in [
        ("before", "img/hero.png"),
        ("after", "old.html"),
        ("after", "nope.css"),
    ] {
        assert_eq!(raw_get(&d, &file(s, path), None).await.0, 404, "{s} {path}");
    }
    // The frame (null origin) reads through its scope, a changed file or not.
    for path in ["styles.css", "logo.svg"] {
        let (status, headers, _) = raw_get(&d, &file("after", path), Some("null")).await;
        assert_eq!(status, 200, "{path}");
        assert_eq!(headers["access-control-allow-origin"], "*", "{path}");
    }
    // The JSON routes stay the app's own.
    assert_eq!(raw_get(&d, &side("after"), Some("null")).await.0, 403);

    // A scope that is not this project's, or not one at all.
    let other = d.state.preview.scopes.mint("another-project").token;
    for bad in [other.as_str(), "0123456789abcdef", "bad!"] {
        let uri = format!("/api/runs/{run}/checkpoint/after/{bad}/styles.css");
        assert_eq!(raw_get(&d, &uri, None).await.0, 404, "{bad}");
        assert_eq!(raw_get(&d, &uri, Some("null")).await.0, 404, "{bad}");
    }
    assert_eq!(
        raw_get(&d, &file("sideways", "styles.css"), None).await.0,
        404
    );
    assert_eq!(
        raw_get(
            &d,
            &format!("/api/runs/nope/checkpoint/after/{scope}/styles.css"),
            None
        )
        .await
        .0,
        404
    );
    // Reading changed nothing.
    assert_eq!(
        std::fs::read(dir.join("styles.css")).unwrap(),
        b"body{color:blue}"
    );

    // A side whose saved bytes changed (#573) is a 404 too, never the
    // project's `styles.css` now.
    let store = d.data.join("checkpoints").join(&project);
    let blob = store
        .join("objects")
        .join(hex::encode(<sha2::Sha256 as sha2::Digest>::digest(
            b"body{}",
        )));
    std::fs::write(&blob, "evil").unwrap();
    assert_eq!(
        raw_get(&d, &file("before", "styles.css"), None).await.0,
        404
    );
    assert_eq!(raw_get(&d, &file("after", "styles.css"), None).await.0, 200);

    // The scope is checked before the checkpoint is read: a record that
    // cannot be read (a link) is the same 404 as any without a scope.
    let record = store.join("turns").join(format!("{run}.json"));
    let copy = store.join("record-copy.json");
    std::fs::rename(&record, &copy).unwrap();
    std::os::unix::fs::symlink(&copy, &record).unwrap();
    let wrong = format!("/api/runs/{run}/checkpoint/after/0123456789abcdef/styles.css");
    assert_eq!(raw_get(&d, &wrong, Some("null")).await.0, 404);
    assert_eq!(raw_get(&d, &wrong, None).await.0, 404);
    assert_eq!(raw_get(&d, &file("after", "styles.css"), None).await.0, 409);
}

/// #602: no path of a Compare frame reads outside the project: `..`
/// (plain, encoded, inside a folder), an absolute path, a link to a file
/// outside, a reserved folder. Each is a 404, the frame's too.
#[tokio::test]
async fn a_compare_frame_reads_nothing_outside_the_project() {
    let d = daemon().await;
    write_mock(&d.mocks, "claude", &turn_claude(&d.mocks, false));
    let (project, conversation) = d.project().await;
    let dir = project_dir(&d, &project);
    seed(&dir);
    let secret = d.tmp.path().join("secret.css");
    std::fs::write(&secret, "secret").unwrap();
    std::os::unix::fs::symlink(&secret, dir.join("link.css")).unwrap();
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    std::os::unix::fs::symlink(d.tmp.path(), dir.join("sub/out")).unwrap();
    let run = run_turn(&d, &project, &conversation).await;
    let scope = d.state.preview.scopes.mint(&project).token;
    let outside = secret.display().to_string();
    for s in ["before", "after"] {
        for path in [
            "../secret.css".to_owned(),
            "%2e%2e/secret.css".to_owned(),
            "%2E%2E%2Fsecret.css".to_owned(),
            "sub/../../secret.css".to_owned(),
            "img/%2e%2e/%2e%2e/secret.css".to_owned(),
            format!("/{outside}"),
            format!("%2F{}", outside.trim_start_matches('/').replace('/', "%2F")),
            "link.css".to_owned(),
            "sub/out/secret.css".to_owned(),
            ".file-versions/anything".to_owned(),
        ] {
            let uri = format!("/api/runs/{run}/checkpoint/{s}/{scope}/{path}");
            for origin in [None, Some("null")] {
                let (status, _, body) = raw_get(&d, &uri, origin).await;
                assert_eq!(status, 404, "{uri} {origin:?}");
                assert!(
                    !String::from_utf8_lossy(&body).contains("secret\""),
                    "{uri}"
                );
                assert_ne!(body, b"secret", "{uri}");
            }
        }
    }
    // The same files inside the project are read.
    let (status, _, body) = raw_get(
        &d,
        &format!("/api/runs/{run}/checkpoint/after/{scope}/styles.css"),
        None,
    )
    .await;
    assert_eq!((status, body.as_slice()), (200, &b"body{color:red}"[..]));
}

/// #602: a turn that changed only the stylesheet a page loads. Compare
/// shows the page it left (the project's now) on both sides, each with the
/// compare script and its own side of `styles.css`.
#[tokio::test]
async fn a_turn_of_only_styles_compares_the_page_it_left() {
    let d = daemon().await;
    let script = format!(
        r#"{PROBES}
IFS= read -r line
printf 'body{{background:green}}' > styles.css
printf '{{"type":"system","subtype":"init","session_id":"s","model":"mock"}}\n'
printf '{{"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn","usage":{{"input_tokens":1}}}}\n'
cat >/dev/null
"#
    );
    write_mock(&d.mocks, "claude", &script);
    let (project, conversation) = d.project().await;
    let dir = project_dir(&d, &project);
    seed(&dir);
    let run = run_turn(&d, &project, &conversation).await;
    let side = |path: &str, s: &str, extra: &str| {
        format!("/api/runs/{run}/checkpoint/file?path={path}&side={s}{extra}")
    };
    for (s, want) in [
        ("before", &b"body{}"[..]),
        ("after", b"body{background:green}"),
    ] {
        let json = d.get_json(&side("index.html", s, "&compare=1")).await;
        assert_eq!(json["status"], "present", "{json}");
        assert_eq!(json["bridged"], true, "{json}");
        assert!(json.get("content").is_none(), "{json}");
        let url = json["frameUrl"].as_str().unwrap().to_owned();
        let (status, headers, body) = raw_get(&d, &url, None).await;
        assert_eq!(status, 200, "{url}");
        let page = String::from_utf8(body).unwrap();
        assert!(
            page.contains("<p>before</p>") && page.contains("data-od-compare"),
            "{page}"
        );
        assert_eq!(headers["content-security-policy"], od_preview::PREVIEW_CSP);
        assert_eq!(headers["cache-control"], "no-store");
        let css = url.replace("index.html?compare=1", "styles.css");
        assert_eq!(raw_get(&d, &css, None).await.2, want, "{s}");
    }
    // The Source tab of a page the turn left: no line changed.
    let same = d
        .get_json(&format!("/api/runs/{run}/checkpoint/diff?path=index.html"))
        .await;
    assert_eq!(
        (same["added"].as_u64(), same["removed"].as_u64()),
        (Some(0), Some(0)),
        "{same}"
    );
    // A page the turn did not change, too large for the compare script:
    // not linked, so the UI says its frames do not scroll together.
    std::fs::write(
        dir.join("big.html"),
        "x".repeat(od_preview::MAX_INJECT_BYTES + 1),
    )
    .unwrap();
    let big = d.get_json(&side("big.html", "after", "&compare=1")).await;
    assert_eq!(big["status"], "present", "{big}");
    assert_eq!(big["bridged"], false, "{big}");
    let url = big["frameUrl"].as_str().unwrap().to_owned();
    let (status, _, body) = raw_get(&d, &url, None).await;
    assert_eq!(status, 200);
    assert!(!String::from_utf8_lossy(&body).contains("data-od-compare"));
    // Outside Compare, a path the turn did not change is still a 404.
    for extra in ["", "&raw=1"] {
        let res = d
            .http
            .get(format!("{}{}", d.base, side("index.html", "after", extra)))
            .send()
            .await
            .unwrap();
        assert_eq!(res.status().as_u16(), 404, "{extra}");
    }
    let none = d
        .http
        .get(format!(
            "{}{}",
            d.base,
            side("nope.html", "after", "&compare=1")
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(none.status().as_u16(), 404);
    let up = d
        .http
        .get(format!(
            "{}{}",
            d.base,
            side("../x.html", "after", "&compare=1")
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(up.status().as_u16(), 404);
}

/// A mock `claude` whose turns change the project in turn: the first
/// writes `index.html` and adds `img/hero.png`, the second writes
/// `index.html` and deletes `old.html`, the third writes `styles.css`.
fn turns_claude(mocks: &Path) -> String {
    format!(
        r#"{PROBES}
IFS= read -r line
n=$(cat "{m}/turns" 2>/dev/null || echo 0)
n=$((n + 1))
echo "$n" > "{m}/turns"
case "$n" in
1) printf '<p>one</p>' > index.html; mkdir -p img; printf '\211PNG\r\n\032\nhero' > img/hero.png ;;
2) printf '<p>two</p>' > index.html; rm -f old.html ;;
*) printf 'body{{color:green}}' > styles.css ;;
esac
printf '{{"type":"system","subtype":"init","session_id":"s","model":"mock"}}\n'
printf '{{"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn","usage":{{"input_tokens":1}}}}\n'
cat >/dev/null
"#,
        m = mocks.display()
    )
}

/// The status and JSON of a `GET`.
async fn get_status(d: &Daemon, path: &str) -> (u16, Value) {
    let res = d
        .http
        .get(format!("{}{path}", d.base))
        .send()
        .await
        .unwrap();
    let status = res.status().as_u16();
    (status, res.json().await.unwrap_or(Value::Null))
}

/// Three turns of `turns_claude` in a new project, `hand.css` written by
/// hand between the second and the third; the project's folder and the
/// runs, oldest first.
async fn three_turns(d: &Daemon) -> (String, PathBuf, [String; 3]) {
    write_mock(&d.mocks, "claude", &turns_claude(&d.mocks));
    let (project, conversation) = d.project().await;
    let dir = project_dir(d, &project);
    seed(&dir);
    let r1 = run_turn(d, &project, &conversation).await;
    let r2 = run_turn(d, &project, &conversation).await;
    std::fs::write(dir.join("hand.css"), "p{}").unwrap();
    let r3 = run_turn(d, &project, &conversation).await;
    (project, dir, [r1, r2, r3])
}

/// #602 PR 3: the points of a project's turns over HTTP, newest first,
/// from any run of the project; two points turns apart compare by their
/// saved lists, a file at a point is read from its bytes (not the
/// project's now), and the page's frame loads the files beside it as the
/// point had them. `side=` reads as before. Only reads.
#[tokio::test]
async fn points_are_listed_compared_and_read_over_http() {
    let d = daemon().await;
    let (_, dir, [r1, r2, r3]) = three_turns(&d).await;

    let list = d
        .get_json(&format!("/api/runs/{r1}/checkpoint/points"))
        .await;
    let ids: Vec<&str> = list["points"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap())
        .collect();
    let want = [
        format!("{r3}:after"),
        format!("{r3}:before"),
        format!("{r2}:after"),
        format!("{r2}:before"),
        format!("{r1}:after"),
        format!("{r1}:before"),
    ];
    assert_eq!(ids, want, "{list}");
    assert_eq!(
        d.get_json(&format!("/api/runs/{r3}/checkpoint/points"))
            .await,
        list
    );
    let points = list["points"].as_array().unwrap();
    for p in points {
        assert!(p.get("unavailable").is_none(), "{p}");
        assert_eq!(p["overlapped"], false, "{p}");
        let (run, side) = p["id"].as_str().unwrap().split_once(':').unwrap();
        assert_eq!(
            (p["runId"].as_str(), p["side"].as_str()),
            (Some(run), Some(side))
        );
    }
    // Nothing changed between the first two turns; `hand.css` between
    // the second and the third.
    let same: Vec<bool> = points
        .iter()
        .map(|p| p["sameAsOlder"].as_bool().unwrap())
        .collect();
    assert_eq!(same, [false, false, false, true, false, false], "{list}");

    let compare =
        |from: &str, to: &str| format!("/api/runs/{r2}/checkpoint/compare?from={from}&to={to}");
    let kinds = |v: &Value| {
        let mut out: Vec<(String, String)> = v["changes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| {
                assert_eq!(c["tooLarge"], false, "{c}");
                (
                    c["path"].as_str().unwrap().to_owned(),
                    c["kind"].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        out.sort();
        out
    };
    let (first, last) = (format!("{r1}:before"), format!("{r3}:after"));
    let far = d.get_json(&compare(&first, &last)).await;
    assert_eq!(
        (far["from"].as_str(), far["to"].as_str()),
        (Some(first.as_str()), Some(last.as_str()))
    );
    assert!(far.get("unavailable").is_none(), "{far}");
    let pairs = |v: &[(&str, &str)]| {
        v.iter()
            .map(|(p, k)| ((*p).to_owned(), (*k).to_owned()))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        kinds(&far),
        pairs(&[
            ("hand.css", "added"),
            ("img/hero.png", "added"),
            ("index.html", "modified"),
            ("old.html", "deleted"),
            ("styles.css", "modified"),
        ]),
        "{far}"
    );
    let back = d.get_json(&compare(&last, &first)).await;
    assert_eq!(
        kinds(&back),
        pairs(&[
            ("hand.css", "deleted"),
            ("img/hero.png", "deleted"),
            ("index.html", "modified"),
            ("old.html", "added"),
            ("styles.css", "modified"),
        ]),
        "{back}"
    );
    // Changed by hand between turns: told by the points, not by a turn.
    let between = d
        .get_json(&compare(&format!("{r2}:after"), &format!("{r3}:before")))
        .await;
    assert_eq!(
        kinds(&between),
        pairs(&[("hand.css", "added")]),
        "{between}"
    );
    assert!(kinds(&d.get_json(&compare(&last, &last)).await).is_empty());

    // A file at a point.
    let at = |point: &str, path: &str, extra: &str| {
        format!("/api/runs/{r3}/checkpoint/file?point={point}&path={path}{extra}")
    };
    for (point, path, want) in [
        (format!("{r1}:before"), "index.html", "<p>before</p>"),
        (format!("{r1}:after"), "index.html", "<p>one</p>"),
        (format!("{r2}:after"), "index.html", "<p>two</p>"),
        (format!("{r2}:after"), "styles.css", "body{}"),
        (format!("{r3}:before"), "hand.css", "p{}"),
    ] {
        let file = d.get_json(&at(&point, path, "")).await;
        assert_eq!(file["status"], "present", "{point} {path} {file}");
        assert_eq!(file["content"], want, "{point} {path}");
        assert_eq!(file["point"].as_str(), Some(point.as_str()));
        assert_eq!(file["side"].as_str(), point.split(':').nth(1));
        assert_eq!(file["bridged"], false);
        assert!(file.get("frameUrl").is_none(), "{file}");
    }
    for (point, path) in [
        (format!("{r1}:before"), "img/hero.png"),
        (format!("{r2}:after"), "old.html"),
        (format!("{r2}:after"), "hand.css"),
        (format!("{r1}:after"), "nope.html"),
    ] {
        let file = d.get_json(&at(&point, path, "")).await;
        assert_eq!(file["status"], "absent", "{point} {path} {file}");
        assert!(file.get("content").is_none(), "{file}");
    }
    let hero = d
        .http
        .get(format!(
            "{}{}",
            d.base,
            at(&format!("{r1}:after"), "img/hero.png", "&raw=1")
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(hero.status().as_u16(), 200);
    assert_eq!(hero.headers()["content-type"], "image/png");
    assert_eq!(hero.headers()["x-content-type-options"], "nosniff");
    assert_eq!(
        hero.headers()["content-security-policy"],
        od_preview::RAW_CSP
    );
    assert_eq!(hero.headers()["cache-control"], "no-store");
    assert_eq!(&hero.bytes().await.unwrap()[..], HERO);
    let (none, _) = get_status(&d, &at(&format!("{r1}:before"), "img/hero.png", "&raw=1")).await;
    assert_eq!(none, 404);

    // A page's frame at a point: the page and what it loads beside it, as
    // the point had them; a file the point did not have is a 404, never
    // the project's now.
    let point = format!("{r1}:after");
    let page = d.get_json(&at(&point, "index.html", "&compare=1")).await;
    assert_eq!(page["bridged"], true, "{page}");
    assert!(page["content"].as_str().unwrap().contains("<p>one</p>"));
    let url = page["frameUrl"].as_str().unwrap().to_owned();
    let prefix = format!("/api/runs/{r3}/checkpoint/at/{r1}%3Aafter/");
    assert!(
        url.starts_with(&prefix) && url.ends_with("/index.html?compare=1"),
        "{url}"
    );
    let absent = d
        .get_json(&at(&format!("{r2}:after"), "old.html", "&compare=1"))
        .await;
    assert!(absent.get("frameUrl").is_none(), "{absent}");
    let (status, headers, body) = raw_get(&d, &url, None).await;
    assert_eq!(status, 200);
    let html = String::from_utf8(body).unwrap();
    assert!(
        html.contains("<p>one</p>") && html.contains("data-od-compare"),
        "{html}"
    );
    assert_eq!(headers["content-security-policy"], od_preview::PREVIEW_CSP);
    assert_eq!(headers["x-content-type-options"], "nosniff");
    assert_eq!(headers["cache-control"], "no-store");
    assert!(!headers.contains_key("etag"));
    let beside = |path: &str| url.replace("index.html?compare=1", path);
    for (path, want) in [
        ("styles.css", &b"body{}"[..]),
        ("img/hero.png", HERO),
        ("old.html", b"<p>old</p>"),
    ] {
        let (status, headers, body) = raw_get(&d, &beside(path), None).await;
        assert_eq!((status, body.as_slice()), (200, want), "{path}");
        assert_eq!(
            headers["content-security-policy"],
            od_preview::PREVIEW_CSP,
            "{path}"
        );
        assert_eq!(headers["cache-control"], "no-store", "{path}");
        assert!(
            !headers.contains_key("access-control-allow-origin"),
            "{path}"
        );
        // Only the frame's null origin reads it through the scope.
        let (status, headers, _) = raw_get(&d, &beside(path), Some("null")).await;
        assert_eq!(status, 200, "{path}");
        assert_eq!(headers["access-control-allow-origin"], "*", "{path}");
    }
    assert_eq!(
        raw_get(&d, &beside("styles.css"), None).await.1["content-type"],
        "text/css; charset=utf-8"
    );
    // In the project now, not at the point.
    assert_eq!(raw_get(&d, &beside("hand.css"), None).await.0, 404);
    // The JSON routes stay the app's own.
    for path in [
        at(&point, "index.html", ""),
        format!("/api/runs/{r3}/checkpoint/points"),
        compare(&first, &last),
    ] {
        assert_eq!(raw_get(&d, &path, Some("null")).await.0, 403, "{path}");
    }

    // A side of a turn reads as before, and names no point.
    let side = d
        .get_json(&format!(
            "/api/runs/{r1}/checkpoint/file?path=index.html&side=after"
        ))
        .await;
    assert_eq!(side["content"], "<p>one</p>", "{side}");
    assert!(side.get("point").is_none(), "{side}");
    // Reading changed nothing.
    assert_eq!(
        std::fs::read(dir.join("index.html")).unwrap(),
        b"<p>two</p>"
    );
    assert_eq!(
        std::fs::read(dir.join("styles.css")).unwrap(),
        b"body{color:green}"
    );
}

/// #602 PR 3: a point of a turn kept in another project, or not kept at
/// all, reads nothing (404) through a run of this project; a name that is
/// not a point's is a 400, and so is a file query with both or neither of
/// `side` and `point`. No path of a point leaves the project: `..`
/// (plain, encoded), absolute, a reserved folder, a link out; each is a
/// 404 with no byte of the file outside, the frame's too. A scope of
/// another project reads nothing.
#[tokio::test]
async fn a_point_reads_nothing_of_another_project_or_outside_it() {
    let d = daemon().await;
    write_mock(&d.mocks, "claude", &turn_claude(&d.mocks, false));
    let (mine, conversation) = d.project().await;
    let dir = project_dir(&d, &mine);
    seed(&dir);
    let secret = d.tmp.path().join("secret.css");
    std::fs::write(&secret, "secret").unwrap();
    std::os::unix::fs::symlink(&secret, dir.join("link.css")).unwrap();
    let run = run_turn(&d, &mine, &conversation).await;
    let (theirs, their_conversation) = d.project().await;
    seed(&project_dir(&d, &theirs));
    let other = run_turn(&d, &theirs, &their_conversation).await;
    let scope = d.state.preview.scopes.mint(&mine).token;
    let their_scope = d.state.preview.scopes.mint(&theirs).token;

    let file = |point: &str, path: &str| {
        format!("/api/runs/{run}/checkpoint/file?point={point}&path={path}")
    };
    let frame = |point: &str, scope: &str, path: &str| {
        format!("/api/runs/{run}/checkpoint/at/{point}/{scope}/{path}")
    };
    let mine_after = format!("{run}:after");
    // Their point, through my run; a run never kept; a run id that is no id.
    for point in [
        format!("{other}:after"),
        format!("{other}:before"),
        "nope:after".to_owned(),
        "..:after".to_owned(),
    ] {
        let (status, body) = get_status(&d, &file(&point, "index.html")).await;
        assert_eq!(status, 404, "{point} {body}");
        let (status, body) = get_status(&d, &format!("{}&raw=1", file(&point, "index.html"))).await;
        assert_eq!(status, 404, "{point} {body}");
        for (from, to) in [
            (point.as_str(), mine_after.as_str()),
            (mine_after.as_str(), point.as_str()),
        ] {
            let (status, body) = get_status(
                &d,
                &format!("/api/runs/{run}/checkpoint/compare?from={from}&to={to}"),
            )
            .await;
            assert_eq!(status, 404, "{from} {to} {body}");
        }
        for origin in [None, Some("null")] {
            let (status, _, body) = raw_get(&d, &frame(&point, &scope, "index.html"), origin).await;
            assert_eq!(status, 404, "{point} {origin:?}");
            assert!(
                !String::from_utf8_lossy(&body).contains("<p>after</p>"),
                "{point}"
            );
        }
    }
    // Their run lists their points only; an unknown run none.
    let theirs_list = d
        .get_json(&format!("/api/runs/{other}/checkpoint/points"))
        .await;
    assert!(
        theirs_list["points"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["runId"] == other.as_str()),
        "{theirs_list}"
    );
    assert_eq!(
        get_status(&d, "/api/runs/nope/checkpoint/points").await.0,
        404
    );
    assert_eq!(
        get_status(
            &d,
            &format!("/api/runs/nope/checkpoint/file?point={mine_after}&path=index.html")
        )
        .await
        .0,
        404
    );

    // Not a point's name: 400 (a frame's: 404, as a side that is none).
    for bad in [
        "",
        "x",
        &run,
        &format!("{run}:sideways"),
        &format!("{run}:after:x"),
    ] {
        let (status, body) = get_status(&d, &file(bad, "index.html")).await;
        assert_eq!(status, 400, "{bad} {body}");
        let (status, _) = get_status(
            &d,
            &format!("/api/runs/{run}/checkpoint/compare?from={bad}&to={mine_after}"),
        )
        .await;
        assert_eq!(status, 400, "{bad}");
        if !bad.is_empty() {
            assert_eq!(
                raw_get(&d, &frame(bad, &scope, "index.html"), None).await.0,
                404,
                "{bad}"
            );
        }
    }
    for both in [
        format!("/api/runs/{run}/checkpoint/file?path=index.html&side=after&point={mine_after}"),
        format!("/api/runs/{run}/checkpoint/file?path=index.html"),
    ] {
        assert_eq!(get_status(&d, &both).await.0, 400, "{both}");
    }

    let outside = secret.display().to_string();
    for path in [
        "../secret.css".to_owned(),
        "%2e%2e/secret.css".to_owned(),
        "%2E%2E%2Fsecret.css".to_owned(),
        "img/%2e%2e/%2e%2e/secret.css".to_owned(),
        format!("/{outside}"),
        format!("%2F{}", outside.trim_start_matches('/').replace('/', "%2F")),
        ".file-versions/anything".to_owned(),
        "link.css".to_owned(),
    ] {
        for point in [format!("{run}:before"), mine_after.clone()] {
            let (status, body) = get_status(&d, &file(&point, &path)).await;
            assert_ne!(body["status"], "present", "{point} {path} {body}");
            assert!(body.get("content").is_none(), "{point} {path} {body}");
            if path != "link.css" {
                assert_eq!(status, 404, "{point} {path} {body}");
            }
            let raw = format!("{}&raw=1", file(&point, &path));
            let (status, _, body) = raw_get(&d, &raw, None).await;
            assert_eq!(status, 404, "{raw}");
            assert_ne!(body, b"secret", "{raw}");
            for origin in [None, Some("null")] {
                let uri = frame(&point, &scope, &path);
                let (status, _, body) = raw_get(&d, &uri, origin).await;
                assert_eq!(status, 404, "{uri} {origin:?}");
                assert_ne!(body, b"secret", "{uri}");
            }
        }
    }
    // A scope of another project, or none at all.
    for bad in [their_scope.as_str(), "0123456789abcdef"] {
        for origin in [None, Some("null")] {
            let uri = frame(&mine_after, bad, "styles.css");
            assert_eq!(raw_get(&d, &uri, origin).await.0, 404, "{uri}");
        }
    }
    // The same file inside the project, at my point, is read.
    let (status, _, body) = raw_get(&d, &frame(&mine_after, &scope, "styles.css"), None).await;
    assert_eq!((status, body.as_slice()), (200, &b"body{color:red}"[..]));
}

/// #602 PR 3: bytes that are not what was saved are never sent. A blob
/// changed on disk is `unavailable` at each point that names it, a 404 for
/// `raw=1` and the frame, while the other files still read. A saved list
/// changed on disk makes its point `gone` in the list and in a compare.
#[tokio::test]
async fn a_point_whose_bytes_changed_sends_none_of_them() {
    let d = daemon().await;
    let (project, _, [r1, r2, _]) = three_turns(&d).await;
    let store = d.data.join("checkpoints").join(&project);
    let sha = |bytes: &[u8]| hex::encode(<sha2::Sha256 as sha2::Digest>::digest(bytes));
    std::fs::write(store.join("objects").join(sha(b"<p>one</p>")), "evil").unwrap();

    let at = |point: &str, path: &str, extra: &str| {
        format!("/api/runs/{r2}/checkpoint/file?point={point}&path={path}{extra}")
    };
    for point in [format!("{r1}:after"), format!("{r2}:before")] {
        let file = d.get_json(&at(&point, "index.html", "&compare=1")).await;
        assert_eq!(file["status"], "unavailable", "{point} {file}");
        assert!(file.get("content").is_none(), "{file}");
        assert!(file.get("frameUrl").is_none(), "{file}");
        let (status, _, body) = raw_get(&d, &at(&point, "index.html", "&raw=1"), None).await;
        assert_eq!(status, 404, "{point}");
        assert_ne!(body, b"evil");
    }
    let still = d
        .get_json(&at(&format!("{r1}:after"), "styles.css", ""))
        .await;
    assert_eq!(still["content"], "body{}", "{still}");
    let scope = d.state.preview.scopes.mint(&project).token;
    let frame = |path: &str| format!("/api/runs/{r2}/checkpoint/at/{r1}:after/{scope}/{path}");
    let (status, _, body) = raw_get(&d, &frame("index.html?compare=1"), None).await;
    assert_eq!(status, 404);
    assert!(!String::from_utf8_lossy(&body).contains("evil"));
    assert_eq!(raw_get(&d, &frame("styles.css"), None).await.0, 200);

    // The list of the first turn's start, changed on disk.
    let record: Value = serde_json::from_slice(
        &std::fs::read(store.join("turns").join(format!("{r1}.json"))).unwrap(),
    )
    .unwrap();
    let start = record["startManifest"].as_str().unwrap();
    std::fs::write(store.join("manifests").join(format!("{start}.json")), "[]").unwrap();
    let list = d
        .get_json(&format!("/api/runs/{r2}/checkpoint/points"))
        .await;
    let first = list["points"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == format!("{r1}:before"))
        .unwrap()
        .clone();
    assert_eq!(first["unavailable"], "gone", "{list}");
    let gone = d
        .get_json(&format!(
            "/api/runs/{r2}/checkpoint/compare?from={r1}:before&to={r2}:after"
        ))
        .await;
    assert_eq!(gone["unavailable"], "gone", "{gone}");
    assert_eq!(gone["changes"], json!([]), "{gone}");
    let file = d
        .get_json(&at(&format!("{r1}:before"), "styles.css", ""))
        .await;
    assert_eq!(file["status"], "unavailable", "{file}");
    assert_eq!(
        raw_get(&d, &frame("styles.css").replace(":after", ":before"), None)
            .await
            .0,
        404
    );
}

/// #602 PR 4: the Source tab of two points: the line diff of a page from
/// one point to another, each read from its saved bytes (turns apart, not
/// the turn's own sides); a page absent at a point is empty there. A point
/// not kept in the run's project, or one of the two only, reads nothing.
#[tokio::test]
async fn two_points_diff_by_their_saved_pages() {
    let d = daemon().await;
    let (_, _, [r1, r2, r3]) = three_turns(&d).await;
    let diff = |from: &str, to: &str, path: &str| {
        format!("/api/runs/{r3}/checkpoint/diff?path={path}&from={from}&to={to}")
    };
    let far = d
        .get_json(&diff(
            &format!("{r1}:before"),
            &format!("{r2}:after"),
            "index.html",
        ))
        .await;
    assert_eq!(
        (far["added"].as_u64(), far["removed"].as_u64()),
        (Some(1), Some(1)),
        "{far}"
    );
    let text = far.to_string();
    assert!(
        text.contains("<p>before</p>") && text.contains("<p>two</p>"),
        "{far}"
    );
    assert!(
        !text.contains("<p>one</p>"),
        "not the first turn's own after: {far}"
    );
    // The same point on both sides: no line changed.
    let same = d
        .get_json(&diff(
            &format!("{r2}:after"),
            &format!("{r3}:after"),
            "index.html",
        ))
        .await;
    assert_eq!(
        (same["added"].as_u64(), same["removed"].as_u64()),
        (Some(0), Some(0)),
        "{same}"
    );
    // Absent at the second point: every line removed.
    let gone = d
        .get_json(&diff(
            &format!("{r1}:after"),
            &format!("{r2}:after"),
            "old.html",
        ))
        .await;
    assert_eq!(
        (gone["added"].as_u64(), gone["removed"].as_u64()),
        (Some(0), Some(1)),
        "{gone}"
    );
    assert!(gone.to_string().contains("<p>old</p>"), "{gone}");
    // `side` diff still reads the turn's own sides.
    let own = d
        .get_json(&format!("/api/runs/{r2}/checkpoint/diff?path=index.html"))
        .await;
    assert!(own.to_string().contains("<p>one</p>"), "{own}");
    // Another project's point, a bad name, one of the two only, a path
    // out of the project.
    let (project, conversation) = d.project().await;
    seed(&project_dir(&d, &project));
    let other = run_turn(&d, &project, &conversation).await;
    for (path, want) in [
        (
            diff(
                &format!("{other}:after"),
                &format!("{r2}:after"),
                "index.html",
            ),
            404,
        ),
        (diff("nope", &format!("{r2}:after"), "index.html"), 400),
        (
            format!("/api/runs/{r3}/checkpoint/diff?path=index.html&from={r1}:after"),
            400,
        ),
        (
            diff(&format!("{r1}:after"), &format!("{r2}:after"), "../x.html"),
            404,
        ),
    ] {
        assert_eq!(get_status(&d, &path).await.0, want, "{path}");
    }
}

/// Uploads `name` into `comments/`, for the draft session `draft` if any;
/// the path the daemon gave it.
async fn upload_comment_image(
    d: &Daemon,
    project: &str,
    name: &str,
    draft: Option<&str>,
) -> String {
    const BOUNDARY: &str = "XBOUNDARY";
    let mut body =
        format!("--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"dir\"\r\n\r\ncomments\r\n");
    if let Some(s) = draft {
        body.push_str(&format!(
            "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"draft\"\r\n\r\n{s}\r\n"
        ));
    }
    body.push_str(&format!(
        "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: image/png\r\n\r\nPNGDATA\r\n--{BOUNDARY}--\r\n"
    ));
    let res = d
        .http
        .post(format!("{}/api/projects/{project}/upload", d.base))
        .header(
            "content-type",
            format!("multipart/form-data; boundary={BOUNDARY}"),
        )
        .body(body)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 200);
    let v: Value = res.json().await.unwrap();
    v["files"][0]["path"].as_str().unwrap().to_owned()
}

/// #602 PR 3: a point's frame finds a file the page names as the project's
/// disk does (od-store invariant 12): `img/Logo.png` for the point's
/// `img/logo.png`. And two points compare without the images of comments
/// not sent yet (invariant 6), while an image a comment was sent with is
/// listed.
#[tokio::test]
async fn a_points_frame_finds_names_as_the_disk_does_and_lists_no_draft() {
    let d = daemon().await;
    write_mock(&d.mocks, "claude", &turns_claude(&d.mocks));
    let (project, conversation) = d.project().await;
    let dir = project_dir(&d, &project);
    seed(&dir);
    std::fs::create_dir_all(dir.join("img")).unwrap();
    std::fs::write(dir.join("img/logo.png"), "L").unwrap();
    let r1 = run_turn(&d, &project, &conversation).await;
    let draft = upload_comment_image(&d, &project, "draft.png", Some("s1")).await;
    let sent = upload_comment_image(&d, &project, "sent.png", None).await;
    let r2 = run_turn(&d, &project, &conversation).await;

    let scope = d.state.preview.scopes.mint(&project).token;
    let frame = |path: &str| format!("/api/runs/{r2}/checkpoint/at/{r1}:after/{scope}/{path}");
    for path in ["img/logo.png", "img/Logo.png", "IMG/LOGO.PNG"] {
        let (status, _, body) = raw_get(&d, &frame(path), None).await;
        assert_eq!((status, body.as_slice()), (200, &b"L"[..]), "{path}");
    }
    assert_eq!(raw_get(&d, &frame("img/nope.png"), None).await.0, 404);
    // The compare list and a file's read keep the name as the point has it.
    let at = d
        .get_json(&format!(
            "/api/runs/{r2}/checkpoint/file?point={r1}:after&path=img/Logo.png"
        ))
        .await;
    assert_eq!(at["status"], "absent", "{at}");

    let compare = d
        .get_json(&format!(
            "/api/runs/{r2}/checkpoint/compare?from={r1}:after&to={r2}:after"
        ))
        .await;
    let mut paths: Vec<&str> = compare["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["path"].as_str().unwrap())
        .collect();
    paths.sort_unstable();
    let mut want = vec!["index.html", "old.html", sent.as_str()];
    want.sort_unstable();
    assert_eq!(paths, want, "{compare} draft {draft}");
}

/// #602 PR 3: a turn still going lists its points as `running`; a compare
/// with one answers that, and a file at one is `unavailable` (no bytes for
/// `raw=1`, no frame, the frame's route a 404). Once the turn ends they
/// read. A record that is a link is a 409 only behind the frame's scope.
#[tokio::test]
async fn a_running_turns_points_read_nothing_until_it_ends() {
    let d = daemon().await;
    write_mock(&d.mocks, "claude", &turn_claude(&d.mocks, true));
    let (project, conversation) = d.project().await;
    seed(&project_dir(&d, &project));
    let run = d
        .start(json!({"agentId": "claude", "projectId": project,
                      "conversationId": conversation, "message": "restyle"}))
        .await
        .run_id;
    let wrote = d.mocks.join("wrote");
    until("the agent wrote", || wrote.exists()).await;

    let list = d
        .get_json(&format!("/api/runs/{run}/checkpoint/points"))
        .await;
    let why: Vec<&str> = list["points"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["unavailable"].as_str().unwrap())
        .collect();
    assert_eq!(why, ["running", "running"], "{list}");
    let compare = format!("/api/runs/{run}/checkpoint/compare?from={run}:before&to={run}:after");
    let running = d.get_json(&compare).await;
    assert_eq!(running["unavailable"], "running", "{running}");
    assert_eq!(running["changes"], json!([]));
    let at = |extra: &str| {
        format!("/api/runs/{run}/checkpoint/file?point={run}:before&path=index.html{extra}")
    };
    let file = d.get_json(&at("&compare=1")).await;
    assert_eq!(file["status"], "unavailable", "{file}");
    assert!(
        file.get("frameUrl").is_none() && file.get("content").is_none(),
        "{file}"
    );
    assert_eq!(get_status(&d, &at("&raw=1")).await.0, 404);
    let scope = d.state.preview.scopes.mint(&project).token;
    let frame = |point: &str, scope: &str| {
        format!("/api/runs/{run}/checkpoint/at/{run}:{point}/{scope}/index.html")
    };
    assert_eq!(raw_get(&d, &frame("before", &scope), None).await.0, 404);

    std::fs::write(d.mocks.join("go"), "").unwrap();
    d.events(&run, None).await;
    d.settled_messages(&project, &conversation).await;
    let file = d.get_json(&at("")).await;
    assert_eq!(file["content"], "<p>before</p>", "{file}");
    let (status, _, body) = raw_get(&d, &frame("after", &scope), None).await;
    assert_eq!((status, body.as_slice()), (200, &b"<p>after</p>"[..]));

    // The scope is checked before the record is read: one that is a link
    // is the same 404 as any without a scope, a 409 behind it.
    let store = d.data.join("checkpoints").join(&project);
    let record = store.join("turns").join(format!("{run}.json"));
    let copy = store.join("record-copy.json");
    std::fs::rename(&record, &copy).unwrap();
    std::os::unix::fs::symlink(&copy, &record).unwrap();
    for origin in [None, Some("null")] {
        let wrong = frame("after", "0123456789abcdef");
        assert_eq!(raw_get(&d, &wrong, origin).await.0, 404, "{origin:?}");
    }
    assert_eq!(raw_get(&d, &frame("after", &scope), None).await.0, 409);
}

/// Every file of the project folder by its path, with its bytes: the
/// project's own record (`.open-design`), the pages' histories
/// (`.file-versions`, a Restore version each undo writes) and a temp file
/// a write stopped by a crash leaves (`.od-tmp-*`) are the app's, not the
/// project's.
fn project_files(dir: &Path) -> Vec<(String, Vec<u8>)> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if [".open-design", ".file-versions"].contains(&name.as_str())
                || name.starts_with(".od-tmp-")
            {
                continue;
            }
            let path = entry.path();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                let rel = path.strip_prefix(root).unwrap().to_string_lossy();
                out.push((rel.replace('\\', "/"), std::fs::read(&path).unwrap()));
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

/// `files` as [`project_files`] lists them.
fn listed(files: &[(&str, &[u8])]) -> Vec<(String, Vec<u8>)> {
    let mut out: Vec<_> = files
        .iter()
        .map(|(p, b)| ((*p).to_owned(), b.to_vec()))
        .collect();
    out.sort();
    out
}

/// The project after [`three_turns`] kept at the first turn's start, but
/// `styles.css` changed by hand (`styles`).
fn at_first_start(styles: &[u8]) -> Vec<(String, Vec<u8>)> {
    listed(&[
        ("index.html", b"<p>before</p>"),
        ("old.html", b"<p>old</p>"),
        ("styles.css", styles),
    ])
}

/// The keep turns' records in the project's checkpoint store.
fn keep_records(d: &Daemon, project: &str) -> Vec<Value> {
    let turns = d.data.join("checkpoints").join(project).join("turns");
    let mut out: Vec<Value> = std::fs::read_dir(&turns)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("keep-"))
        .map(|e| serde_json::from_slice(&std::fs::read(e.path()).unwrap()).unwrap())
        .collect();
    out.sort_by_key(|r| r["runId"].as_str().unwrap().to_owned());
    out
}

/// #602 PR 6: Keep at a point over HTTP. The plan lists what the keep
/// writes and the file it leaves (changed by hand since the last turn),
/// and changes nothing; the keep is a new turn, `keep-<uuid>`, that writes
/// the plan, leaves that file and lists it; its Undo through `…/undo`
/// (found by its record, with no message) puts back the project byte for
/// byte as it was before the keep, and Redo the point again.
#[tokio::test]
async fn a_point_is_kept_over_http_and_undone() {
    let d = daemon().await;
    let (project, dir, [r1, _, r3]) = three_turns(&d).await;
    std::fs::write(dir.join("styles.css"), "p{color:blue}").unwrap();
    let was = project_files(&dir);
    let point = format!("{r1}:before");

    let plan_url = format!("/api/runs/{r3}/checkpoint/keep?point={point}");
    let (_, headers, _) = raw_get(&d, &plan_url, None).await;
    assert_eq!(headers["cache-control"], "no-store");
    let plan = d.get_json(&plan_url).await;
    assert_eq!(plan["point"], point.as_str(), "{plan}");
    let mut writes: Vec<(String, String)> = plan["writes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            assert_eq!(c["tooLarge"], false, "{c}");
            (
                c["path"].as_str().unwrap().to_owned(),
                c["kind"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    writes.sort();
    let want: Vec<(String, String)> = [
        ("hand.css", "deleted"),
        ("img/hero.png", "deleted"),
        ("index.html", "modified"),
        ("old.html", "added"),
    ]
    .iter()
    .map(|(p, k)| ((*p).to_owned(), (*k).to_owned()))
    .collect();
    assert_eq!(writes, want, "{plan}");
    assert_eq!(
        plan["left"],
        json!([{"path": "styles.css", "reason": "changed_since"}])
    );
    assert_eq!(project_files(&dir), was, "the plan changed the project");
    assert!(keep_records(&d, &project).is_empty());

    let (status, kept) = post(&d, &format!("/api/runs/{r3}/keep?point={point}")).await;
    assert_eq!(status, 200, "{kept}");
    let keep = kept["runId"].as_str().unwrap().to_owned();
    assert!(keep.starts_with("keep-"), "{kept}");
    assert_eq!(kept["projectId"], project.as_str());
    assert_eq!(kept["state"], "done", "{kept}");
    assert_eq!(
        kept["skipped"],
        json!([{"path": "styles.css", "reason": "changed_since"}])
    );
    assert_eq!(project_files(&dir), at_first_start(b"p{color:blue}"));
    assert!(
        trashed(&d).iter().any(|b| b == HERO),
        "hero.png in the trash"
    );
    let cp = d.get_json(&format!("/api/runs/{keep}/checkpoint")).await;
    assert_eq!(cp["state"], "done", "{cp}");

    let (status, undone) = post(&d, &format!("/api/runs/{keep}/undo")).await;
    assert_eq!(status, 200, "{undone}");
    assert_eq!(undone["state"], "undone", "{undone}");
    assert_eq!(project_files(&dir), was, "undo of the keep");
    let (status, redone) = post(&d, &format!("/api/runs/{keep}/redo")).await;
    assert_eq!(status, 200, "{redone}");
    assert_eq!(project_files(&dir), at_first_start(b"p{color:blue}"));

    // A keep with nothing to write is refused, why said, no turn made:
    // only the file changed by hand differs, then nothing.
    let again = format!("/api/runs/{r3}/keep?point={point}");
    for (styles, why) in [(None, "changed_since"), (Some("body{}"), "same")] {
        if let Some(styles) = styles {
            std::fs::write(dir.join("styles.css"), styles).unwrap();
        }
        let before = project_files(&dir);
        let (status, body) = post(&d, &again).await;
        assert_eq!(status, 409, "{why}: {body}");
        assert_eq!(body["error"]["code"], "TURN_NOT_UNDOABLE");
        assert_eq!(body["error"]["params"]["reason"], why, "{body}");
        assert_eq!(project_files(&dir), before, "{why}");
    }
    assert_eq!(keep_records(&d, &project).len(), 1);
}

/// The keep turns' rows of a conversation (#602 PR 7a).
async fn keep_rows(d: &Daemon, project: &str, conversation: &str) -> Vec<Value> {
    d.settled_messages(project, conversation)
        .await
        .into_iter()
        .filter(|m| m["role"] == "keep")
        .collect()
}

/// #602 PR 7a: a keep that writes adds exactly one row to its chat: role
/// `keep`, its own run, the point and what it wrote and left, and a text
/// naming the point by its turn's number. The row's run undoes and
/// redoes the keep, with no second row. A refused keep (409, a chat of
/// another project or none: 404 before anything is written) adds none.
/// With no `conversation` the row goes in the chat of the keep's run.
#[tokio::test]
async fn a_keep_is_one_row_in_its_chat_that_undoes_it() {
    let d = daemon().await;
    let (project, dir, [r1, _, r3]) = three_turns(&d).await;
    let conversation = d.state.store.conversations_of_run(&r1).unwrap()[0].clone();
    std::fs::write(dir.join("styles.css"), "p{color:blue}").unwrap();
    let was = project_files(&dir);
    let messages = d.settled_messages(&project, &conversation).await.len();

    // Refused: nothing to write (the project is r3's end but the file
    // changed by hand), a chat of another project, a chat of none.
    let (status, body) = post(&d, &format!("/api/runs/{r3}/keep?point={r3}:after")).await;
    assert_eq!(status, 409, "{body}");
    let (_, other) = d.project().await;
    for cid in [other.as_str(), "nope"] {
        let (status, body) = post(
            &d,
            &format!("/api/runs/{r3}/keep?point={r1}:before&conversation={cid}"),
        )
        .await;
        assert_eq!(status, 404, "{cid}: {body}");
        assert_eq!(body["error"]["code"], "CONVERSATION_NOT_FOUND", "{body}");
    }
    assert_eq!(project_files(&dir), was);
    assert!(keep_records(&d, &project).is_empty());
    assert_eq!(
        d.settled_messages(&project, &conversation).await.len(),
        messages,
        "a refused keep adds no row"
    );

    let (status, kept) = post(
        &d,
        &format!("/api/runs/{r3}/keep?point={r1}:before&conversation={conversation}"),
    )
    .await;
    assert_eq!(status, 200, "{kept}");
    let keep = kept["runId"].as_str().unwrap().to_owned();
    let all = d.settled_messages(&project, &conversation).await;
    assert_eq!(all.len(), messages + 1);
    let row = &all[messages];
    assert_eq!(row["role"], "keep", "{row}");
    assert_eq!(row["runId"], keep.as_str());
    assert!(row.get("runStatus").is_none_or(Value::is_null), "{row}");
    assert_eq!(
        row["keep"],
        json!({"runId": r1, "side": "before", "written": 4, "left": 1})
    );
    assert_eq!(
        row["content"],
        "Kept the project as it was before turn 1. Files written: 4. Left as they were: 1."
    );

    // Its run undoes and redoes the keep; no second row.
    let (status, undone) = post(&d, &format!("/api/runs/{keep}/undo")).await;
    assert_eq!(status, 200, "{undone}");
    assert_eq!(project_files(&dir), was, "undo from the keep's row");
    let (status, _) = post(&d, &format!("/api/runs/{keep}/redo")).await;
    assert_eq!(status, 200);
    assert_eq!(project_files(&dir), at_first_start(b"p{color:blue}"));
    assert_eq!(keep_rows(&d, &project, &conversation).await.len(), 1);

    // No chat named: the chat of the run the keep was asked from.
    let (status, again) = post(&d, &format!("/api/runs/{r3}/keep?point={r1}:after")).await;
    assert_eq!(status, 200, "{again}");
    let rows = keep_rows(&d, &project, &conversation).await;
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!(rows[1]["runId"], again["runId"]);
    assert_eq!(rows[1]["keep"]["side"], "after");
    assert!(
        rows[1]["content"]
            .as_str()
            .unwrap()
            .starts_with("Kept the project as it was after turn 1."),
        "{}",
        rows[1]
    );
    // The answer carries the row, for the chat to show it at once.
    assert_eq!(again["message"], rows[1], "{again}");
    // The transcript export says what the row kept.
    let md = d
        .http
        .get(format!(
            "{}/api/projects/{project}/conversations/{conversation}/transcript",
            d.base
        ))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(
        md.contains("\n## Keep\n\nKept the project as it was before turn 1."),
        "{md}"
    );

    // A fork holds the runs too: with no chat named, which one is not
    // guessed (400, nothing written); named, the row goes in it alone.
    let res = d
        .post(
            &format!("/api/projects/{project}/conversations"),
            &json!({ "seedFromConversationId": conversation }),
        )
        .await;
    assert_eq!(res.status(), 200);
    let fork = res.json::<Value>().await.unwrap()["conversation"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let now = project_files(&dir);
    let (status, body) = post(&d, &format!("/api/runs/{r3}/keep?point={r1}:before")).await;
    assert_eq!(status, 400, "{body}");
    assert_eq!(project_files(&dir), now);
    let (status, body) = post(
        &d,
        &format!("/api/runs/{r3}/keep?point={r1}:before&conversation={fork}"),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        keep_rows(&d, &project, &fork).await.len(),
        3,
        "2 copied, 1 new"
    );
    assert_eq!(keep_rows(&d, &project, &conversation).await.len(), 2);
}

/// I6 (#602): a keep while a run of the project goes is refused (409
/// `running`), with nothing changed and no keep turn made, as an undo
/// is; once the run ends the same keep goes.
#[tokio::test]
async fn keep_while_a_run_goes_is_refused() {
    let d = daemon().await;
    write_mock(&d.mocks, "claude", &turn_claude(&d.mocks, true));
    let (project, conversation) = d.project().await;
    let dir = project_dir(&d, &project);
    seed(&dir);
    // The first turn does not wait.
    std::fs::write(d.mocks.join("go"), "").unwrap();
    let r1 = run_turn(&d, &project, &conversation).await;
    std::fs::remove_file(d.mocks.join("go")).unwrap();
    std::fs::remove_file(d.mocks.join("wrote")).unwrap();
    let point = format!("{r1}:before");
    let keep = format!("/api/runs/{r1}/keep?point={point}");

    let r2 = d
        .start(json!({"agentId": "claude", "projectId": project,
                      "conversationId": conversation, "message": "again"}))
        .await
        .run_id;
    let wrote = d.mocks.join("wrote");
    until("the agent wrote", || wrote.exists()).await;
    let was = project_files(&dir);
    let (status, body) = post(&d, &keep).await;
    assert_eq!(status, 409, "{body}");
    assert_eq!(body["error"]["code"], "TURN_NOT_UNDOABLE");
    assert_eq!(body["error"]["params"]["reason"], "running");
    assert_eq!(project_files(&dir), was);
    assert!(keep_records(&d, &project).is_empty());

    std::fs::write(d.mocks.join("go"), "").unwrap();
    d.events(&r2, None).await;
    d.settled_messages(&project, &conversation).await;
    let (status, kept) = post(&d, &keep).await;
    assert_eq!(status, 200, "{kept}");
    assert_eq!(
        project_files(&dir),
        listed(&[
            ("index.html", b"<p>before</p>"),
            ("old.html", b"<p>old</p>"),
            ("styles.css", b"body{}"),
        ])
    );
}

/// I6 (#602): a keep cut short (the app stopped as it wrote `index.html`,
/// here a panic in its worker) loses nothing: its record waits
/// (`redoing`), the next keep of the same point finishes it as the same
/// turn, and its Undo puts back the project as it was before the first
/// keep.
#[tokio::test]
async fn a_keep_cut_short_finishes_on_keep_again() {
    let d = daemon().await;
    let (project, dir, [r1, _, r3]) = three_turns(&d).await;
    let was = project_files(&dir);
    let keep = format!("/api/runs/{r3}/keep?point={r1}:before");
    let page = dir.join("index.html");
    od_store::files::agent_hook::arm(&page, 1, || panic!("the app stops (test)"));
    let (status, body) = post(&d, &keep).await;
    assert!(
        !od_store::files::agent_hook::armed(&page),
        "the keep never wrote index.html"
    );
    assert_eq!(status, 500, "{body}");
    let records = keep_records(&d, &project);
    assert_eq!(records.len(), 1, "{records:?}");
    let cut = records[0]["runId"].as_str().unwrap().to_owned();
    assert_eq!(records[0]["state"], "redoing", "{records:?}");
    assert_eq!(
        std::fs::read(&page).unwrap(),
        b"<p>two</p>",
        "index.html written"
    );
    // A point not kept in the project finishes nothing.
    let cut_short = project_files(&dir);
    let (status, body) = post(&d, &format!("/api/runs/{r3}/keep?point=nope:before")).await;
    assert_eq!(status, 404, "{body}");
    assert_eq!(
        project_files(&dir),
        cut_short,
        "the keep cut short was finished"
    );
    assert_eq!(keep_records(&d, &project)[0]["state"], "redoing");

    let (status, kept) = post(&d, &keep).await;
    assert_eq!(status, 200, "{kept}");
    assert_eq!(kept["runId"], cut.as_str(), "a second keep turn was made");
    assert_eq!(kept["state"], "done", "{kept}");
    assert_eq!(keep_records(&d, &project).len(), 1);
    // The keep cut short had no row (it never answered); finished, it has
    // one (#602 PR 7a).
    let conversation = d.state.store.conversations_of_run(&r3).unwrap()[0].clone();
    let rows = keep_rows(&d, &project, &conversation).await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["runId"], cut.as_str());
    assert_eq!(kept["message"], rows[0]);
    assert_eq!(project_files(&dir), at_first_start(b"body{}"));

    let (status, undone) = post(&d, &format!("/api/runs/{cut}/undo")).await;
    assert_eq!(status, 200, "{undone}");
    assert_eq!(project_files(&dir), was, "undo of the keep cut short");
}

/// #602 PR 7a: a keep cut short gets its row when another keep finishes
/// it, before that keep's own; refused after finishing it (409: the
/// project is the point already), the other keep has none.
#[tokio::test]
async fn a_keep_cut_short_gets_its_row_when_another_keep_finishes_it() {
    for refused in [false, true] {
        let d = daemon().await;
        let (project, dir, [r1, _, r3]) = three_turns(&d).await;
        let conversation = d.state.store.conversations_of_run(&r3).unwrap()[0].clone();
        let page = dir.join("index.html");
        od_store::files::agent_hook::arm(&page, 1, || panic!("the app stops (test)"));
        let (status, _) = post(&d, &format!("/api/runs/{r3}/keep?point={r1}:before")).await;
        assert_eq!(status, 500);
        let cut = keep_records(&d, &project)[0]["runId"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(keep_rows(&d, &project, &conversation).await.is_empty());

        let point = if refused {
            format!("{cut}:after")
        } else {
            format!("{r1}:after")
        };
        let (status, body) = post(&d, &format!("/api/runs/{r3}/keep?point={point}")).await;
        let rows = keep_rows(&d, &project, &conversation).await;
        assert_eq!(rows[0]["runId"], cut.as_str(), "{rows:?}");
        assert_eq!(rows[0]["keep"]["side"], "before");
        if refused {
            assert_eq!(status, 409, "{body}");
            assert_eq!(body["error"]["params"]["reason"], "same", "{body}");
            assert_eq!(rows.len(), 1, "{rows:?}");
        } else {
            assert_eq!(status, 200, "{body}");
            assert_eq!(rows.len(), 2, "{rows:?}");
            assert_eq!(rows[1]["runId"], body["runId"]);
        }
    }
}

/// #602 PR 6: a keep and its plan act only in the run's project, and only
/// for the app. A point of another project's turn, of no turn, or a run
/// that is none is a 404; a name that is not a point's a 400; a `POST`
/// from another page or a sandboxed frame (`Origin: null`) is refused
/// before it, as an undo's; a plan reads nothing for a sandboxed frame.
/// None changes a file of either project.
#[tokio::test]
async fn a_keep_of_another_projects_point_or_from_another_page_changes_nothing() {
    let d = daemon().await;
    write_mock(&d.mocks, "claude", &turn_claude(&d.mocks, false));
    let (mine, conversation) = d.project().await;
    let dir = project_dir(&d, &mine);
    seed(&dir);
    let run = run_turn(&d, &mine, &conversation).await;
    let (theirs, their_conversation) = d.project().await;
    let their_dir = project_dir(&d, &theirs);
    seed(&their_dir);
    let other = run_turn(&d, &theirs, &their_conversation).await;
    let (was, their_was) = (project_files(&dir), project_files(&their_dir));

    for (run, point, want) in [
        (run.as_str(), format!("{other}:before"), 404),
        (other.as_str(), format!("{run}:before"), 404),
        (run.as_str(), "nope:before".to_owned(), 404),
        (run.as_str(), "..:before".to_owned(), 404),
        ("nope", format!("{run}:before"), 404),
        (run.as_str(), format!("{run}:sideways"), 400),
        (run.as_str(), run.clone(), 400),
        (run.as_str(), "abc".to_owned(), 400),
    ] {
        let (status, body) = post(&d, &format!("/api/runs/{run}/keep?point={point}")).await;
        assert_eq!(status, want, "keep {run} {point} {body}");
        let (status, body) = get_status(
            &d,
            &format!("/api/runs/{run}/checkpoint/keep?point={point}"),
        )
        .await;
        assert_eq!(status, want, "plan {run} {point} {body}");
    }
    // No point at all: axum's own 400 (plain text), as for a compare.
    assert_eq!(post(&d, &format!("/api/runs/{run}/keep")).await.0, 400);
    let (status, _) = get_status(&d, &format!("/api/runs/{run}/checkpoint/keep")).await;
    assert_eq!(status, 400);
    let point = format!("{run}:before");
    let keep = format!("/api/runs/{run}/keep?point={point}");
    for origin in ["http://evil.example", "null"] {
        let res = d
            .http
            .post(format!("{}{keep}", d.base))
            .header("origin", origin)
            .json(&json!({}))
            .send()
            .await
            .unwrap();
        assert_eq!(res.status().as_u16(), 403, "keep from Origin {origin}");
    }
    let plan = format!("/api/runs/{run}/checkpoint/keep?point={point}");
    assert_eq!(raw_get(&d, &plan, Some("null")).await.0, 403);
    assert_eq!(project_files(&dir), was);
    assert_eq!(project_files(&their_dir), their_was);
    assert!(keep_records(&d, &mine).is_empty());
    assert!(keep_records(&d, &theirs).is_empty());
    // The same keep from the app goes.
    let (status, kept) = post(&d, &keep).await;
    assert_eq!(status, 200, "{kept}");
    assert_eq!(project_files(&their_dir), their_was);
}

/// #602 PR 6, invariant 6: a keep never touches the image of a comment not
/// sent yet, nor lists it. Uploaded after the first turn, it is in the
/// baseline once the second ends: the keep of the first turn's start
/// leaves it where it is, its plan names it nowhere, and the keep's Undo
/// leaves it too. An image uploaded with no draft (a comment sent) is a
/// project file: the keep sends it to the trash, as the plan says.
#[tokio::test]
async fn a_keep_never_touches_or_lists_an_image_of_a_comment_not_sent() {
    let d = daemon().await;
    write_mock(&d.mocks, "claude", &turns_claude(&d.mocks));
    let (project, conversation) = d.project().await;
    let dir = project_dir(&d, &project);
    seed(&dir);
    let r1 = run_turn(&d, &project, &conversation).await;
    let draft = upload_comment_image(&d, &project, "pin.png", Some("s1")).await;
    let sent = upload_comment_image(&d, &project, "sent.png", None).await;
    let plan_url = format!("/api/runs/{r1}/checkpoint/keep?point={r1}:before");
    let named = |plan: &Value| -> Vec<String> {
        ["writes", "left"]
            .iter()
            .flat_map(|list| plan[*list].as_array().unwrap().iter())
            .map(|c| c["path"].as_str().unwrap().to_owned())
            .collect()
    };
    // Not in the baseline yet: it would be left as changed by hand.
    let plan = d.get_json(&plan_url).await;
    assert!(!named(&plan).contains(&draft), "{plan}");
    let r2 = run_turn(&d, &project, &conversation).await;
    // In the baseline now: it would go to the trash.
    let plan = d.get_json(&plan_url).await;
    assert!(!named(&plan).contains(&draft), "{plan}");
    assert!(
        plan["writes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["path"] == sent.as_str() && c["kind"] == "deleted"),
        "{plan}"
    );

    let (status, kept) = post(&d, &format!("/api/runs/{r2}/keep?point={r1}:before")).await;
    assert_eq!(status, 200, "{kept}");
    let touched: Vec<&str> = ["changes", "skipped"]
        .iter()
        .flat_map(|list| kept[*list].as_array().unwrap().iter())
        .map(|c| c["path"].as_str().unwrap())
        .collect();
    assert!(!touched.contains(&draft.as_str()), "{kept}");
    assert_eq!(std::fs::read(dir.join(&draft)).unwrap(), b"PNGDATA");
    assert!(!dir.join(&sent).exists(), "{kept}");
    let keep = kept["runId"].as_str().unwrap().to_owned();
    let (status, undone) = post(&d, &format!("/api/runs/{keep}/undo")).await;
    assert_eq!(status, 200, "{undone}");
    assert_eq!(std::fs::read(dir.join(&draft)).unwrap(), b"PNGDATA");
    assert_eq!(std::fs::read(dir.join(&sent)).unwrap(), b"PNGDATA");
}
