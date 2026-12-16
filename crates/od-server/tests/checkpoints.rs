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
