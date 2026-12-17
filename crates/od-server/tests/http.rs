//! HTTP round trips through the real router (spec 5.7, M1 criteria).

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use crate::common;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use common::content_root;
use http_body_util::BodyExt;
use od_content::ContentRoots;
use od_contracts::{
    CreateProjectRequest, CreateProjectResponse, FileVersionsResponse, ProjectManifest,
    ProjectMetadata, ProjectsResponse,
};
use od_server::{AppState, router};
use od_store::PROJECT_MANIFEST_PATH;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tower::ServiceExt;

struct Harness {
    _tmp: tempfile::TempDir,
    data: PathBuf,
    state: AppState,
}

fn harness_with(resource_root: &Path) -> Harness {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let state = common::state(
        &data,
        ContentRoots::bundled(resource_root).with_user_root(&data),
        resource_root,
    );
    Harness {
        _tmp: tmp,
        data,
        state,
    }
}

/// Small router without the real catalogue (fast).
fn harness() -> Harness {
    let empty = std::env::temp_dir().join("od-empty-content-for-tests");
    harness_with(&empty)
}

struct Reply {
    status: StatusCode,
    headers: axum::http::HeaderMap,
    body: Vec<u8>,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|_| panic!("json body, got {:?}", String::from_utf8_lossy(&self.body)))
    }
    fn typed<T: serde::de::DeserializeOwned>(&self) -> T {
        serde_json::from_slice(&self.body).unwrap()
    }
}

impl Harness {
    async fn send(&self, req: Request<Body>) -> Reply {
        let res = router(self.state.clone()).oneshot(req).await.unwrap();
        let status = res.status();
        let headers = res.headers().clone();
        let body = res.into_body().collect().await.unwrap().to_bytes().to_vec();
        Reply {
            status,
            headers,
            body,
        }
    }

    async fn get(&self, uri: &str) -> Reply {
        self.send(Request::get(uri).body(Body::empty()).unwrap())
            .await
    }

    async fn json(&self, method: &str, uri: &str, body: &Value) -> Reply {
        self.send(
            Request::builder()
                .method(method)
                .uri(uri)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
    }

    async fn create_project(&self, name: &str) -> String {
        let r = self
            .json("POST", "/api/projects", &json!({ "name": name }))
            .await;
        assert_eq!(r.status, StatusCode::OK, "{:?}", r.json());
        r.typed::<CreateProjectResponse>().project.id
    }

    async fn write(&self, id: &str, name: &str, content: &str) -> Reply {
        self.json(
            "POST",
            &format!("/api/projects/{id}/files"),
            &json!({ "name": name, "content": content }),
        )
        .await
    }
}

#[tokio::test]
async fn health_and_version() {
    let h = harness();
    let r = h.get("/api/health").await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json()["ok"], true);
    let r = h.get("/api/version").await;
    assert_eq!(r.json()["name"], "contour");
}

#[tokio::test]
async fn license_files_are_served_from_next_to_the_content() {
    let h = harness_with(&content_root());
    for name in od_server::routes::licenses::FILES {
        let r = h.get(&format!("/api/licenses/{name}")).await;
        assert_eq!(r.status, StatusCode::OK, "{name}");
        assert_eq!(r.headers[header::CONTENT_TYPE], "text/plain; charset=utf-8");
        let text = String::from_utf8(r.body).unwrap();
        let on_disk = std::fs::read_to_string(content_root().join("..").join(name)).unwrap();
        assert_eq!(text, on_disk, "{name}");
    }
    let notice = h.get("/api/licenses/NOTICE").await;
    assert!(String::from_utf8_lossy(&notice.body).contains("nexu-io"));
    // Only the listed files: nothing else next to the content root.
    for bad in ["Cargo.toml", "..%2FCargo.toml", "license"] {
        let r = h.get(&format!("/api/licenses/{bad}")).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{bad}");
    }
}

#[tokio::test]
async fn project_crud_round_trip_creates_folder_and_manifest() {
    let h = harness();
    let r = h
        .json(
            "POST",
            "/api/projects",
            &json!({ "name": "  Landing  ", "skillId": "web-prototype", "metadata": { "kind": "prototype", "custom": 1 } }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK);
    let created: CreateProjectResponse = r.typed();
    let id = created.project.id.clone();
    assert_eq!(created.project.name, "Landing");
    assert!(!created.conversation_id.is_empty());

    let dir = h.data.join("projects").join(&id);
    assert!(dir.is_dir(), "projects/<id>/ exists");
    let manifest: ProjectManifest =
        serde_json::from_slice(&std::fs::read(dir.join(PROJECT_MANIFEST_PATH)).unwrap()).unwrap();
    assert_eq!(manifest.schema_version, 1);
    assert_eq!(
        (manifest.id.as_str(), manifest.name.as_str()),
        (id.as_str(), "Landing")
    );
    assert_eq!(manifest.skill_id.as_deref(), Some("web-prototype"));

    let list: ProjectsResponse = h.get("/api/projects").await.typed();
    assert_eq!(list.projects.len(), 1);
    assert_eq!(list.projects[0].entry_file, None, "no HTML yet, no cover");
    std::fs::write(dir.join("home.html"), b"<h1>hi</h1>").unwrap();
    let list: ProjectsResponse = h.get("/api/projects").await.typed();
    assert_eq!(
        list.projects[0].entry_file.as_deref(),
        Some("home.html"),
        "the list names each project's cover file"
    );
    let got = h.get(&format!("/api/projects/{id}")).await.json();
    assert_eq!(
        got["project"]["metadata"]["custom"], 1,
        "unknown metadata round-trips"
    );

    let r = h
        .json(
            "PATCH",
            &format!("/api/projects/{id}"),
            &json!({ "name": "Renamed", "skillId": null }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json()["project"]["skillId"], Value::Null);
    let manifest: ProjectManifest =
        serde_json::from_slice(&std::fs::read(dir.join(PROJECT_MANIFEST_PATH)).unwrap()).unwrap();
    assert_eq!(manifest.name, "Renamed", "manifest follows updates");
    assert_eq!(manifest.skill_id, None);

    // The films it rendered (MP4 export records) go with it.
    let book = h
        .state
        .store
        .data_dir()
        .root()
        .join("media-renders")
        .join(format!("{id}.json"));
    std::fs::create_dir_all(book.parent().unwrap()).unwrap();
    std::fs::write(&book, "{}").unwrap();
    let r = h
        .send(
            Request::delete(format!("/api/projects/{id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(!dir.exists(), "folder removed");
    assert!(!book.exists(), "film records removed");
    assert_eq!(
        h.get(&format!("/api/projects/{id}")).await.status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn create_rejects_base_dir_and_bad_input() {
    let h = harness();
    let r = h
        .json(
            "POST",
            "/api/projects",
            &json!({ "name": "x", "metadata": { "baseDir": "/etc" } }),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(r.json()["error"]["code"], "BAD_REQUEST");
    let r = h
        .json("POST", "/api/projects", &json!({ "name": "  " }))
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let r = h
        .json("POST", "/api/projects", &json!({ "id": "..", "name": "x" }))
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let r = h
        .send(
            Request::post("/api/projects")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from("{not json"))
                .unwrap(),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(r.json()["error"]["message"].is_string());
}

#[tokio::test]
async fn duplicate_copies_files() {
    let h = harness();
    let id = h.create_project("Source").await;
    assert_eq!(
        h.write(&id, "index.html", "<h1>hi</h1>").await.status,
        StatusCode::OK
    );
    assert_eq!(
        h.write(&id, "assets/a.css", "a{}").await.status,
        StatusCode::OK
    );
    let r = h
        .send(
            Request::post(format!("/api/projects/{id}/duplicate"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK);
    let body = r.json();
    assert_eq!(body["project"]["name"], "Copy of Source");
    let mut copied: Vec<String> = serde_json::from_value(body["copiedFiles"].clone()).unwrap();
    copied.sort();
    assert_eq!(copied, ["assets/a.css", "index.html"]);
    let new_id = body["project"]["id"].as_str().unwrap();
    let r = h
        .get(&format!("/api/projects/{new_id}/files/index.html"))
        .await;
    assert_eq!(r.body, b"<h1>hi</h1>");
    assert!(
        h.data
            .join("projects")
            .join(new_id)
            .join(PROJECT_MANIFEST_PATH)
            .is_file()
    );
}

#[tokio::test]
async fn files_write_list_read_rename_delete_upload() {
    let h = harness();
    let id = h.create_project("Files").await;
    let r = h.write(&id, "pages/my page.html", "<p>x</p>").await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(
        r.json()["file"]["name"],
        "pages/my-page.html",
        "segments sanitized"
    );
    let r = h
        .json(
            "POST",
            &format!("/api/projects/{id}/files"),
            &json!({ "name": "logo.png", "content": "iVBORw0K", "encoding": "base64" }),
        )
        .await;
    assert_eq!(r.json()["file"]["kind"], "image");
    let r = h
        .json(
            "POST",
            &format!("/api/projects/{id}/files"),
            &json!({ "name": "logo.png", "content": "x", "overwrite": false }),
        )
        .await;
    assert_eq!(r.status, StatusCode::CONFLICT);

    let list = h.get(&format!("/api/projects/{id}/files")).await;
    assert_eq!(list.headers[header::CACHE_CONTROL], "no-store");
    let names: Vec<String> = list.json()["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap().to_owned())
        .collect();
    assert!(names.contains(&"pages/my-page.html".to_owned()));
    assert!(
        !names.iter().any(|n| n.contains(".open-design")),
        "manifest hidden"
    );

    let r = h
        .json(
            "POST",
            &format!("/api/projects/{id}/files/rename"),
            &json!({ "from": "pages/my-page.html", "to": "index.html" }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.json());
    assert_eq!(
        h.get(&format!("/api/projects/{id}/files/index.html"))
            .await
            .body,
        b"<p>x</p>"
    );
    assert_eq!(
        h.get(&format!("/api/projects/{id}/files/pages/my-page.html"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );

    let r = h
        .send(
            Request::delete(format!("/api/projects/{id}/files/index.html"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK);
    let r = h
        .send(
            Request::delete(format!("/api/projects/{id}/files/index.html"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert_eq!(r.json()["error"]["code"], "FILE_NOT_FOUND");

    let boundary = "XBOUNDARY";
    let multipart = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"dir\"\r\n\r\nuploads\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"files\"; filename=\"photo 1.png\"\r\nContent-Type: image/png\r\n\r\nPNGDATA\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"files\"; filename=\"photo 1.png\"\r\nContent-Type: image/png\r\n\r\nPNG2\r\n--{boundary}--\r\n"
    );
    let r = h
        .send(
            Request::post(format!("/api/projects/{id}/upload"))
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(multipart))
                .unwrap(),
        )
        .await;
    assert_eq!(
        r.status,
        StatusCode::OK,
        "{:?}",
        String::from_utf8_lossy(&r.body)
    );
    let up = r.json();
    assert_eq!(up["files"][0]["name"], "uploads/photo-1.png");
    assert_eq!(
        up["files"][1]["name"], "uploads/photo-1-1.png",
        "no overwrite on upload"
    );
    assert_eq!(up["files"][0]["originalName"], "photo 1.png");
}

/// Spec 5.7: traversal, symlink escape and hidden segments in imported
/// folders all answer 400 or 403 (at least 10 cases).
#[tokio::test]
async fn path_traversal_table() {
    let h = harness();
    let id = h.create_project("Guarded").await;
    let project_dir = h.data.join("projects").join(&id);
    let outside = h.data.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("secret.txt"), "top secret").unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, project_dir.join("link")).unwrap();
        std::os::unix::fs::symlink(outside.join("secret.txt"), project_dir.join("leak.txt"))
            .unwrap();
        std::os::unix::fs::symlink(outside.join("nope.txt"), project_dir.join("dangling.txt"))
            .unwrap();
    }

    // Imported (folder) project: hidden segments are off limits.
    let import_dir = h.data.join("imported");
    std::fs::create_dir_all(import_dir.join(".ssh")).unwrap();
    std::fs::write(import_dir.join(".ssh/id_rsa"), "KEY").unwrap();
    let (imported, _) = h
        .state
        .store
        .create_project(CreateProjectRequest {
            name: "Imported".to_owned(),
            metadata: Some(ProjectMetadata {
                base_dir: Some(import_dir.to_string_lossy().into_owned()),
                imported_from: Some("folder".to_owned()),
                ..ProjectMetadata::default()
            }),
            ..CreateProjectRequest::default()
        })
        .unwrap();
    let imp = imported.id;

    let reads = [
        format!("/api/projects/{id}/files/..%2F..%2Fapp.sqlite"),
        format!("/api/projects/{id}/files/a/..%2F..%2F..%2Foutside%2Fsecret.txt"),
        format!("/api/projects/{id}/raw/..%2Foutside%2Fsecret.txt"),
        format!("/api/projects/{id}/files/%2Fetc%2Fpasswd"),
        format!("/api/projects/{id}/files/C:%5Cwindows%5Cwin.ini"),
        format!("/api/projects/{id}/files/.file-versions/x/manifest.json"),
        format!("/api/projects/{id}/files/.open-design/project.json"),
        // macOS/Windows file systems ignore case: reserved names must too.
        format!("/api/projects/{id}/files/.OPEN-DESIGN/project.json"),
        format!("/api/projects/{id}/raw/.Open-Design/project.json"),
        format!("/api/projects/{id}/raw/.File-Versions/x/manifest.json"),
        format!("/api/projects/{id}/files/a%00b"),
        format!("/api/projects/{id}/files/..%5C..%5Capp.sqlite"),
        format!("/api/projects/{imp}/files/.ssh/id_rsa"),
        format!("/api/projects/{imp}/raw/.ssh/id_rsa"),
        #[cfg(unix)]
        format!("/api/projects/{id}/files/link/secret.txt"),
        #[cfg(unix)]
        format!("/api/projects/{id}/raw/leak.txt"),
    ];
    for uri in &reads {
        let r = h.get(uri).await;
        assert!(
            r.status == StatusCode::BAD_REQUEST || r.status == StatusCode::FORBIDDEN,
            "{uri} must be 400/403, got {} {:?}",
            r.status,
            String::from_utf8_lossy(&r.body)
        );
        assert!(!String::from_utf8_lossy(&r.body).contains("top secret"));
        assert!(!String::from_utf8_lossy(&r.body).contains("KEY"));
    }

    let writes = [
        (id.as_str(), "../escape.html"),
        (id.as_str(), "/abs.html"),
        (id.as_str(), ".file-versions/x.html"),
        (imp.as_str(), ".ssh/authorized_keys"),
        #[cfg(unix)]
        (id.as_str(), "link/planted.txt"),
        #[cfg(unix)]
        (id.as_str(), "dangling.txt"),
    ];
    for (pid, name) in writes {
        let r = h.write(pid, name, "pwned").await;
        assert!(
            r.status == StatusCode::BAD_REQUEST || r.status == StatusCode::FORBIDDEN,
            "write {name} must be 400/403, got {}",
            r.status
        );
    }
    assert!(!outside.join("planted.txt").exists());
    assert!(!outside.join("nope.txt").exists());

    let r = h
        .json(
            "POST",
            &format!("/api/projects/{id}/files/rename"),
            &json!({ "from": "../outside/secret.txt", "to": "stolen.txt" }),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let r = h
        .send(
            Request::delete(format!(
                "/api/projects/{id}/files/..%2Foutside%2Fsecret.txt"
            ))
            .body(Body::empty())
            .unwrap(),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(outside.join("secret.txt").exists());
    for uri in [
        format!("/api/projects/{id}/files/.OPEN-DESIGN/project.json"),
        format!("/api/projects/{id}/files/.Open-Design/project.json"),
    ] {
        let r = h
            .send(Request::delete(uri.as_str()).body(Body::empty()).unwrap())
            .await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "delete {uri}");
    }
    let r = h
        .json(
            "POST",
            &format!("/api/projects/{id}/files/rename"),
            &json!({ "from": ".OPEN-DESIGN/project.json", "to": "stolen.json" }),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(
        project_dir.join(PROJECT_MANIFEST_PATH).is_file(),
        "manifest survives"
    );

    // Unicode case folding (review round 2): APFS folds `ſ` to `s` and `ﬁ`
    // to `fi`. On case-sensitive file systems these are just missing files
    // (404); either way they must never reach the reserved folders.
    h.write(&id, "index.html", "<p>history</p>").await;
    let history = std::fs::read_dir(project_dir.join(".file-versions"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .file_name()
        .to_string_lossy()
        .into_owned();
    let manifest_before = std::fs::read(project_dir.join(PROJECT_MANIFEST_PATH)).unwrap();
    let folded = [
        format!("/api/projects/{id}/raw/.open-de%C5%BFign/project.json"),
        format!("/api/projects/{id}/files/.open-de%C5%BFign/project.json"),
        format!("/api/projects/{id}/raw/.%EF%AC%81le-versions/{history}/manifest.json"),
        format!("/api/projects/{id}/files/.%EF%AC%81le-versions/{history}/manifest.json"),
    ];
    for uri in &folded {
        let r = h.get(uri).await;
        assert_ne!(r.status, StatusCode::OK, "GET {uri}");
        let r = h
            .send(Request::delete(uri.as_str()).body(Body::empty()).unwrap())
            .await;
        assert_ne!(r.status, StatusCode::OK, "DELETE {uri}");
    }
    assert_eq!(
        std::fs::read(project_dir.join(PROJECT_MANIFEST_PATH)).unwrap(),
        manifest_before,
        "manifest intact"
    );
    assert!(
        project_dir
            .join(".file-versions")
            .join(&history)
            .join("manifest.json")
            .is_file()
    );
    assert!(reads.len() + writes.len() + 5 >= 10);
}

/// Review round 1, item 1: same-name uploads in parallel never overwrite.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_same_name_uploads_keep_every_file() {
    const N: usize = 16;
    let h = harness();
    let id = h.create_project("Race").await;
    let boundary = "RACEBOUNDARY";
    let mut tasks = Vec::new();
    for i in 0..N {
        let state = h.state.clone();
        let uri = format!("/api/projects/{id}/upload");
        let body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"files\"; filename=\"same.png\"\r\nContent-Type: image/png\r\n\r\npayload-{i}\r\n--{boundary}--\r\n"
        );
        tasks.push(tokio::spawn(async move {
            let req = Request::post(uri)
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(body))
                .unwrap();
            let res = router(state).oneshot(req).await.unwrap();
            let status = res.status();
            let bytes = res.into_body().collect().await.unwrap().to_bytes();
            (status, serde_json::from_slice::<Value>(&bytes).unwrap())
        }));
    }
    let mut names = std::collections::BTreeSet::new();
    for task in tasks {
        let (status, body) = task.await.unwrap();
        assert_eq!(status, StatusCode::OK, "{body}");
        names.insert(body["files"][0]["name"].as_str().unwrap().to_owned());
    }
    assert_eq!(names.len(), N, "every upload got its own name: {names:?}");
    let dir = h.data.join("projects").join(&id);
    let mut payloads: Vec<String> = names
        .iter()
        .map(|n| std::fs::read_to_string(dir.join(n)).unwrap())
        .collect();
    payloads.sort();
    let mut expected: Vec<String> = (0..N).map(|i| format!("payload-{i}")).collect();
    expected.sort();
    assert_eq!(payloads, expected, "no upload's bytes were lost");
}

/// Review round 1, item 1: `overwrite: false` is atomic under contention.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_create_only_writes_have_one_winner() {
    const N: usize = 12;
    let h = harness();
    let id = h.create_project("CreateNew").await;
    let mut tasks = Vec::new();
    for i in 0..N {
        let state = h.state.clone();
        let uri = format!("/api/projects/{id}/files");
        tasks.push(tokio::spawn(async move {
            let req = Request::post(uri)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "name": "once.txt", "content": format!("writer-{i}"), "overwrite": false })
                        .to_string(),
                ))
                .unwrap();
            router(state).oneshot(req).await.unwrap().status()
        }));
    }
    let mut ok = 0;
    for task in tasks {
        match task.await.unwrap() {
            StatusCode::OK => ok += 1,
            StatusCode::CONFLICT => {}
            other => panic!("unexpected {other}"),
        }
    }
    assert_eq!(ok, 1, "exactly one create-only write succeeds");
}

/// Review round 1, item 2: restore writes back to the exact file name even
/// when the sanitizer would change it.
#[tokio::test]
async fn restore_targets_unsanitized_file_name() {
    let h = harness();
    let id = h.create_project("Spaces").await;
    let dir = h.data.join("projects").join(&id);
    // Agents write straight to disk with any name.
    std::fs::write(dir.join("My Page.html"), "<p>v1</p>").unwrap();
    let listed: FileVersionsResponse = h
        .get(&format!("/api/projects/{id}/files/My%20Page.html/versions"))
        .await
        .typed();
    let v1 = listed.versions[0].id.clone();
    std::fs::write(dir.join("My Page.html"), "<p>v2-edited</p>").unwrap();
    let r = h
        .send(
            Request::post(format!(
                "/api/projects/{id}/files/My%20Page.html/versions/{v1}/restore"
            ))
            .body(Body::empty())
            .unwrap(),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.json());
    assert_eq!(r.json()["file"]["name"], "My Page.html");
    assert_eq!(
        std::fs::read(dir.join("My Page.html")).unwrap(),
        b"<p>v1</p>"
    );
    assert!(
        !dir.join("My-Page.html").exists(),
        "no sanitized twin created"
    );
    let listed: FileVersionsResponse = h
        .get(&format!("/api/projects/{id}/files/My%20Page.html/versions"))
        .await
        .typed();
    // v1, the agent's edit kept before the restore overwrote it, the restore.
    assert_eq!(listed.versions.len(), 3);
    assert!(listed.versions[2].current);
    let kept: serde_json::Value = h
        .get(&format!(
            "/api/projects/{id}/files/My%20Page.html/versions/{}",
            listed.versions[1].id
        ))
        .await
        .json();
    assert_eq!(kept["content"], "<p>v2-edited</p>", "{kept}");
}

/// Review round 1, item 3: each HTML write through the API is a version.
#[tokio::test]
async fn html_writes_create_versions() {
    let h = harness();
    let id = h.create_project("Saves").await;
    for content in ["<p>one</p>", "<p>two</p>", "<p>three</p>", "<p>three</p>"] {
        assert_eq!(h.write(&id, "a.html", content).await.status, StatusCode::OK);
    }
    let listed: FileVersionsResponse = h
        .get(&format!("/api/projects/{id}/files/a.html/versions"))
        .await
        .typed();
    assert_eq!(
        listed.versions.len(),
        3,
        "unchanged rewrite adds no version"
    );
    for (version, content) in
        listed
            .versions
            .iter()
            .zip(["<p>one</p>", "<p>two</p>", "<p>three</p>"])
    {
        let r = h
            .get(&format!(
                "/api/projects/{id}/files/a.html/versions/{}",
                version.id
            ))
            .await;
        assert_eq!(r.json()["content"], content);
    }
    assert!(listed.versions[2].current);
    h.write(&id, "style.css", "a{}").await;
    assert_eq!(
        h.get(&format!("/api/projects/{id}/files/style.css/versions"))
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
}

/// Review round 1, item 5: a vanished import folder is never recreated.
#[tokio::test]
async fn missing_import_folder_is_not_recreated() {
    let h = harness();
    let import_dir = h.data.join("external-drive/work");
    std::fs::create_dir_all(&import_dir).unwrap();
    let import_req = |dir: &Path| CreateProjectRequest {
        name: "Imported".to_owned(),
        metadata: Some(ProjectMetadata {
            base_dir: Some(dir.to_string_lossy().into_owned()),
            imported_from: Some("folder".to_owned()),
            ..ProjectMetadata::default()
        }),
        ..CreateProjectRequest::default()
    };
    let (project, _) = h
        .state
        .store
        .create_project(import_req(&import_dir))
        .unwrap();
    let id = project.id;
    std::fs::remove_dir_all(h.data.join("external-drive")).unwrap();

    let r = h.write(&id, "index.html", "<p>x</p>").await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    assert_eq!(r.json()["error"]["code"], "CONFLICT");
    let boundary = "B";
    let r = h
        .send(
            Request::post(format!("/api/projects/{id}/upload"))
                .header(header::CONTENT_TYPE, format!("multipart/form-data; boundary={boundary}"))
                .body(Body::from(format!(
                    "--{boundary}\r\nContent-Disposition: form-data; name=\"files\"; filename=\"a.png\"\r\n\r\nx\r\n--{boundary}--\r\n"
                )))
                .unwrap(),
        )
        .await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    let r = h
        .json(
            "PATCH",
            &format!("/api/projects/{id}"),
            &json!({ "name": "Renamed" }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "metadata edits still work");
    assert!(
        !h.data.join("external-drive").exists(),
        "folder not recreated"
    );

    let missing = h.data.join("never-existed");
    assert!(h.state.store.create_project(import_req(&missing)).is_err());
    assert!(!missing.exists());
}

#[tokio::test]
async fn raw_has_etag_304_and_ranges() {
    let h = harness();
    let id = h.create_project("Raw").await;
    h.write(&id, "index.html", "0123456789").await;
    let uri = format!("/api/projects/{id}/raw/index.html");
    let r = h.get(&uri).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.body, b"0123456789");
    assert_eq!(r.headers[header::CONTENT_TYPE], "text/html; charset=utf-8");
    let etag = r.headers[header::ETAG].to_str().unwrap().to_owned();
    assert!(etag.starts_with("W/\""));
    assert!(r.headers.contains_key(header::LAST_MODIFIED));

    let r = h
        .send(
            Request::get(&uri)
                .header(header::IF_NONE_MATCH, &etag)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(r.status, StatusCode::NOT_MODIFIED);
    assert!(r.body.is_empty());

    let r = h
        .send(
            Request::get(&uri)
                .header(header::IF_NONE_MATCH, "W/\"stale\"")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK);

    let r = h
        .send(
            Request::get(&uri)
                .header(header::RANGE, "bytes=2-5")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(r.status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(r.body, b"2345");
    assert_eq!(r.headers[header::CONTENT_RANGE], "bytes 2-5/10");

    let r = h
        .send(
            Request::get(&uri)
                .header(header::RANGE, "bytes=50-")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(r.status, StatusCode::RANGE_NOT_SATISFIABLE);

    // The project's own preview frame (WebKit sends its page as `Referer`).
    let r = h
        .send(
            Request::get(&uri)
                .header(header::ORIGIN, "null")
                .header(header::HOST, "127.0.0.1:7456")
                .header(
                    header::REFERER,
                    format!("http://127.0.0.1:7456/api/projects/{id}/raw/index.html?bridge=1"),
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.headers[header::ACCESS_CONTROL_ALLOW_ORIGIN], "*");

    assert_eq!(
        h.get(&format!("/api/projects/{id}/raw/missing.png"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn versions_create_list_restore_bytes_exact() {
    let h = harness();
    let id = h.create_project("Versions").await;
    let v1_content = "<!doctype html>\n<p>première — ✓</p>\r\n";
    h.write(&id, "index.html", v1_content).await;

    // Listing bootstraps a baseline from the current content.
    let r = h
        .get(&format!("/api/projects/{id}/files/index.html/versions"))
        .await;
    assert_eq!(r.status, StatusCode::OK);
    let listed: FileVersionsResponse = r.typed();
    assert_eq!(listed.versions.len(), 1);
    let v1 = listed.versions[0].id.clone();

    h.write(&id, "index.html", "<p>second</p>").await;
    let r = h
        .json(
            "POST",
            &format!("/api/projects/{id}/files/index.html/versions"),
            &json!({ "label": "after edit" }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json()["version"]["label"], "after edit");
    // v2 came from the write itself; this explicit snapshot is v3.
    assert_eq!(r.json()["version"]["version"], 3);

    let r = h
        .get(&format!(
            "/api/projects/{id}/files/index.html/versions/{v1}"
        ))
        .await;
    assert_eq!(r.json()["content"], v1_content);

    let r = h
        .send(
            Request::post(format!(
                "/api/projects/{id}/files/index.html/versions/{v1}/restore"
            ))
            .body(Body::empty())
            .unwrap(),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.json());
    assert_eq!(r.json()["version"]["source"], "restore");
    assert_eq!(r.json()["version"]["restoreFromVersionId"], v1.as_str());

    let raw = h.get(&format!("/api/projects/{id}/raw/index.html")).await;
    assert_eq!(
        raw.body,
        v1_content.as_bytes(),
        "restored bytes are identical"
    );

    let listed: FileVersionsResponse = h
        .get(&format!("/api/projects/{id}/files/index.html/versions"))
        .await
        .typed();
    assert_eq!(listed.versions.len(), 4);
    assert!(listed.versions[3].current);

    let r = h
        .send(
            Request::post(format!(
                "/api/projects/{id}/files/index.html/versions/nope/restore"
            ))
            .body(Body::empty())
            .unwrap(),
        )
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    h.write(&id, "a.css", "a{}").await;
    let r = h
        .get(&format!("/api/projects/{id}/files/a.css/versions"))
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn origin_guard() {
    let h = harness();
    let with_origin = |method: &str, uri: &str, origin: &str, host: &str| {
        Request::builder()
            .method(method)
            .uri(uri)
            .header(header::ORIGIN, origin)
            .header(header::HOST, host)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json!({ "name": "x" }).to_string()))
            .unwrap()
    };
    let r = h
        .send(with_origin(
            "POST",
            "/api/projects",
            "https://evil.example",
            "127.0.0.1:7456",
        ))
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let r = h
        .send(with_origin(
            "POST",
            "/api/projects",
            "http://127.0.0.1:7456",
            "127.0.0.1:7456",
        ))
        .await;
    assert_eq!(r.status, StatusCode::OK);
    let r = h
        .send(with_origin(
            "POST",
            "/api/projects",
            "null",
            "127.0.0.1:7456",
        ))
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let r = h
        .send(with_origin(
            "GET",
            "/api/projects",
            "http://localhost",
            "localhost:7456",
        ))
        .await;
    assert_eq!(r.status, StatusCode::OK, "portless loopback GET allowed");
    let r = h
        .send(with_origin(
            "POST",
            "/api/projects",
            "http://localhost",
            "localhost:7456",
        ))
        .await;
    assert_eq!(
        r.status,
        StatusCode::FORBIDDEN,
        "portless loopback write refused"
    );
}

#[tokio::test]
async fn no_origin_still_needs_a_local_host_header() {
    let h = harness();
    let with_host = |host: &str| {
        Request::get("/api/projects")
            .header(header::HOST, host)
            .body(Body::empty())
            .unwrap()
    };
    // DNS rebinding: a page on evil.example resolved to 127.0.0.1 sends
    // same-origin GETs without an Origin header.
    for host in [
        "evil.example:7456",
        "evil.example",
        "127.0.0.1.evil.example:7456",
    ] {
        let r = h.send(with_host(host)).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{host}");
    }
    for host in [
        "127.0.0.1:7456",
        "localhost:7456",
        "[::1]:7456",
        "192.168.1.5:7456",
    ] {
        let r = h.send(with_host(host)).await;
        assert_eq!(r.status, StatusCode::OK, "{host}");
    }
    // Non-HTTP/1.1 clients without Host (and in-process tests) still pass.
    assert_eq!(h.get("/api/projects").await.status, StatusCode::OK);
}

#[tokio::test]
async fn content_endpoints_serve_real_catalogue() {
    let h = harness_with(&content_root());
    let skills = h.get("/api/skills").await.json();
    let skills = skills["skills"].as_array().unwrap();
    assert!(skills.len() >= 150);
    assert!(
        skills
            .iter()
            .all(|s| s.get("body").is_none() && s["hasBody"].is_boolean())
    );

    let first = skills[0]["id"].as_str().unwrap();
    let detail = h.get(&format!("/api/skills/{first}")).await.json();
    assert!(detail["body"].as_str().is_some_and(|b| !b.is_empty()));
    assert_eq!(
        h.get("/api/skills/does-not-exist").await.status,
        StatusCode::NOT_FOUND
    );

    let templates = h.get("/api/design-templates").await.json();
    let templates = templates["designTemplates"].as_array().unwrap();
    assert!(templates.len() >= 100);
    // Rendered examples back the Home gallery thumbnails, derived
    // `<parent>:<key>` entries included.
    let with_example: Vec<&str> = templates
        .iter()
        .filter(|t| t["hasExample"] == true)
        .map(|t| t["id"].as_str().unwrap())
        .collect();
    assert!(with_example.len() >= 100, "{}", with_example.len());
    assert!(with_example.iter().any(|id| id.contains(':')));
    for id in [
        with_example[0],
        *with_example.iter().find(|id| id.contains(':')).unwrap(),
    ] {
        let page = h.get(&format!("/api/design-templates/{id}/example")).await;
        assert_eq!(page.status, StatusCode::OK, "{id}");
        assert!(String::from_utf8_lossy(&page.body).contains("<"), "{id}");
        let csp = page.headers[axum::http::header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap();
        assert!(
            csp.starts_with("default-src 'none'") && csp.ends_with("sandbox"),
            "{csp}"
        );
        assert!(!csp.contains("script-src"), "no script runs: {csp}");
    }
    // Nothing for the CSP to block: no example asks Google Fonts.
    for id in &with_example {
        let page = h.get(&format!("/api/design-templates/{id}/example")).await;
        let html = String::from_utf8_lossy(&page.body);
        assert!(
            !html.contains("fonts.googleapis.com") && !html.contains("fonts.gstatic.com"),
            "{id} still loads Google Fonts"
        );
    }
    let without = templates.iter().find(|t| t["hasExample"] == false);
    if let Some(t) = without {
        let id = t["id"].as_str().unwrap();
        let page = h.get(&format!("/api/design-templates/{id}/example")).await;
        assert_eq!(page.status, StatusCode::NOT_FOUND, "{id}");
    }
    assert_eq!(
        h.get("/api/design-templates/nope/example").await.status,
        StatusCode::NOT_FOUND
    );

    let systems = h.get("/api/design-systems").await.json();
    let systems = systems["designSystems"].as_array().unwrap();
    assert!(systems.len() >= 150);
    let ds_id = systems[0]["id"].as_str().unwrap();
    let ds = h.get(&format!("/api/design-systems/{ds_id}")).await.json();
    assert!(ds["body"].as_str().unwrap().contains('#'));
    assert_eq!(ds["designSystem"]["id"], ds_id);

    let craft = h.get("/api/craft").await.json();
    assert!(
        craft["craft"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["id"] == "typography")
    );
    let typo = h.get("/api/craft/typography").await;
    assert_eq!(typo.status, StatusCode::OK);
    assert_eq!(
        h.get("/api/craft/Bad_Slug").await.status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(h.get("/api/craft/nope").await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn token_required_for_remote_peers_when_configured() {
    let mut h = harness();
    let mut config = (*h.state.config).clone();
    config.api_token = Some("s3cret".to_owned());
    h.state.config = Arc::new(config);
    let remote = |auth: Option<&str>| {
        let mut req = Request::get("/api/projects").body(Body::empty()).unwrap();
        req.extensions_mut().insert(axum::extract::ConnectInfo(
            "192.168.1.20:5000".parse::<std::net::SocketAddr>().unwrap(),
        ));
        if let Some(a) = auth {
            req.headers_mut()
                .insert(header::AUTHORIZATION, a.parse().unwrap());
        }
        req
    };
    assert_eq!(h.send(remote(None)).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        h.send(remote(Some("Bearer s3cret"))).await.status,
        StatusCode::OK
    );
    assert_eq!(
        h.send(remote(Some("Bearer nope"))).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        h.get("/api/projects").await.status,
        StatusCode::OK,
        "loopback/no peer info passes"
    );
}

/// `GET raw` from a page with `Origin: null` with `referer`.
async fn null_origin_read(
    h: &Harness,
    uri: &str,
    referer: Option<&str>,
    host: Option<&str>,
) -> Reply {
    let mut req = Request::get(uri).header(header::ORIGIN, "null");
    if let Some(referer) = referer {
        req = req.header(header::REFERER, referer);
    }
    // A browser always names the host it asks.
    req = req.header(header::HOST, host.unwrap_or("127.0.0.1:7456"));
    h.send(req.body(Body::empty()).unwrap()).await
}

/// #430: a sandboxed page (`Origin: null`) reads a project file through
/// `raw` only as the app's frame of that project; any other gets the file
/// (the guard lets the GET in) but no CORS, so its script cannot read it.
#[tokio::test]
async fn raw_lets_only_the_projects_own_frame_read_it_cross_origin() {
    let h = harness();
    let id = h.create_project("Frame").await;
    let other = h.create_project("Other").await;
    h.write(&id, "data.json", "{}").await;
    let uri = format!("/api/projects/{id}/raw/data.json");
    let app = "http://127.0.0.1:7456";
    let cases: [(Option<String>, Option<&str>, bool, &str); 13] = [
        (
            Some(format!("{app}/api/projects/{id}/raw/index.html?bridge=1")),
            None,
            true,
            "its page",
        ),
        (
            Some(format!(
                "{app}/api/projects/{id}/preview/0123456789abcdef/deck/a.html"
            )),
            None,
            true,
            "its page in a scope",
        ),
        (
            Some(format!(
                "http://localhost:7456/api/projects/{id}/raw/a.html"
            )),
            None,
            true,
            "localhost",
        ),
        (
            Some(format!(
                "http://192.168.1.5:7456/api/projects/{id}/raw/a.html"
            )),
            Some("192.168.1.5:7456"),
            true,
            "LAN, the host asked",
        ),
        (
            None,
            None,
            false,
            "no Referer (Chromium, no-referrer, file://)",
        ),
        (Some(format!("{app}/")), None, false, "the origin alone"),
        (
            Some(format!("{app}/api/projects/{other}/raw/index.html")),
            None,
            false,
            "another project's page",
        ),
        (
            Some(format!("{app}/api/projects/{id}x/raw/index.html")),
            None,
            false,
            "an id that starts like it",
        ),
        (
            Some(format!("{app}/api/projects/{id}/files/index.html")),
            None,
            false,
            "not a preview page",
        ),
        (
            Some(format!("{app}/projects/{id}")),
            None,
            false,
            "the Studio itself is not a frame",
        ),
        (
            Some(format!("http://evil.example/api/projects/{id}/raw/a.html")),
            None,
            false,
            "another site",
        ),
        (
            Some(format!(
                "http://127.0.0.1:8080/api/projects/{id}/raw/a.html"
            )),
            None,
            false,
            "another port",
        ),
        (
            Some(format!("file:///api/projects/{id}/raw/a.html")),
            None,
            false,
            "file://",
        ),
    ];
    for (referer, host, granted, what) in &cases {
        let r = null_origin_read(&h, &uri, referer.as_deref(), *host).await;
        assert_eq!(r.status, StatusCode::OK, "{what}");
        assert_eq!(
            r.headers
                .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                .map(|v| v.to_str().unwrap()),
            granted.then_some("*"),
            "{what}"
        );
        assert_eq!(r.headers[header::VARY], "Origin, Referer", "{what}");
    }
    // A LAN Referer for a request that names another host is not the app.
    let lan = format!("http://192.168.1.5:7456/api/projects/{id}/raw/a.html");
    let r = null_origin_read(&h, &uri, Some(&lan), Some("192.168.1.9:7456")).await;
    assert!(!r.headers.contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN));
    // Not a null origin (no Origin, the app's own): no CORS for a right
    // Referer alone.
    let page = format!("{app}/api/projects/{id}/raw/index.html");
    for origin in [None, Some(app)] {
        let mut req = Request::get(&uri)
            .header(header::HOST, "127.0.0.1:7456")
            .header(header::REFERER, &page);
        if let Some(origin) = origin {
            req = req.header(header::ORIGIN, origin);
        }
        let r = h.send(req.body(Body::empty()).unwrap()).await;
        assert_eq!(r.status, StatusCode::OK, "{origin:?}");
        assert!(
            !r.headers.contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN),
            "{origin:?}"
        );
    }

    // A revalidation answers 304 with the same CORS headers as the 200.
    let etag = h.get(&uri).await.headers[header::ETAG].clone();
    for (referer, granted) in [(Some(page.as_str()), true), (None, false)] {
        let mut req = Request::get(&uri)
            .header(header::ORIGIN, "null")
            .header(header::HOST, "127.0.0.1:7456")
            .header(header::IF_NONE_MATCH, etag.clone());
        if let Some(referer) = referer {
            req = req.header(header::REFERER, referer);
        }
        let r = h.send(req.body(Body::empty()).unwrap()).await;
        assert_eq!(r.status, StatusCode::NOT_MODIFIED);
        assert_eq!(
            r.headers.contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN),
            granted
        );
        assert_eq!(r.headers[header::VARY], "Origin, Referer");
    }
    // And a range (206).
    let r = h
        .send(
            Request::get(&uri)
                .header(header::ORIGIN, "null")
                .header(header::HOST, "127.0.0.1:7456")
                .header(header::REFERER, &page)
                .header(header::RANGE, "bytes=0-0")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(r.status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(r.headers[header::ACCESS_CONTROL_ALLOW_ORIGIN], "*");
}

/// #429: `GET files/<path>` sends a page with the headers `raw` sends, so a
/// project's HTML opened from it runs sandboxed, with no network.
#[tokio::test]
async fn files_serves_a_page_under_the_raw_csp() {
    let h = harness();
    let id = h.create_project("Files CSP").await;
    h.write(&id, "page.html", "<script>alert(1)</script>").await;
    h.write(&id, "pic.svg", "<svg xmlns='http://www.w3.org/2000/svg'/>")
        .await;
    h.write(&id, "notes.txt", "hi").await;
    for (file, document) in [("page.html", true), ("pic.svg", true), ("notes.txt", false)] {
        let r = h.get(&format!("/api/projects/{id}/files/{file}")).await;
        assert_eq!(r.status, StatusCode::OK, "{file}");
        assert_eq!(
            r.headers[header::X_CONTENT_TYPE_OPTIONS],
            "nosniff",
            "{file}"
        );
        assert_eq!(
            r.headers
                .get(header::CONTENT_SECURITY_POLICY)
                .map(|v| v.to_str().unwrap()),
            document.then_some(od_preview::RAW_CSP),
            "{file}"
        );
        let raw = h.get(&format!("/api/projects/{id}/raw/{file}")).await;
        assert_eq!(
            r.headers.get(header::CONTENT_SECURITY_POLICY),
            raw.headers.get(header::CONTENT_SECURITY_POLICY),
            "{file}: as raw"
        );
    }
    // The JSON routes under `files/` keep their own headers.
    let r = h
        .get(&format!("/api/projects/{id}/files/page.html/versions"))
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(!r.headers.contains_key(header::CONTENT_SECURITY_POLICY));
}

/// The two versions' ids of `a.html` after writing `first` then `second`.
async fn two_versions(h: &Harness, id: &str, first: &str, second: &str) -> (String, String) {
    assert_eq!(h.write(id, "a.html", first).await.status, StatusCode::OK);
    assert_eq!(h.write(id, "a.html", second).await.status, StatusCode::OK);
    let listed: FileVersionsResponse = h
        .get(&format!("/api/projects/{id}/files/a.html/versions"))
        .await
        .typed();
    assert_eq!(listed.versions.len(), 2);
    (listed.versions[0].id.clone(), listed.versions[1].id.clone())
}

/// #526: the diff of two versions, by lines, unchanged runs folded; it
/// only reads.
#[tokio::test]
async fn a_version_diff_shows_the_lines_changed_and_folds_the_rest() {
    let h = harness();
    let id = h.create_project("Diff").await;
    let first: String = (1..=20).map(|i| format!("<p>{i}</p>\n")).collect();
    let second = first.replace("<p>10</p>\n", "<p>ten</p>\n<p>ten and a half</p>\n");
    let (a, b) = two_versions(&h, &id, &first, &second).await;
    let dir = h.data.join("projects").join(&id);
    let before = std::fs::read(dir.join("a.html")).unwrap();
    let r = h
        .get(&format!(
            "/api/projects/{id}/files/a.html/versions/diff?a={a}&b={b}"
        ))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.json());
    assert_eq!(
        r.headers.get(header::CACHE_CONTROL).unwrap(),
        "no-store",
        "a diff is never cached"
    );
    let d: od_contracts::VersionDiffResponse = r.typed();
    assert_eq!((d.a.id.as_str(), d.b.id.as_str()), (a.as_str(), b.as_str()));
    assert_eq!((d.added, d.removed), (2, 1));
    use od_contracts::DiffRowKind::{Added, Folded, Removed, Same};
    let kinds: Vec<_> = d.rows.iter().map(|r| r.kind).collect();
    assert_eq!(
        kinds,
        [
            Folded, Same, Same, Same, Removed, Added, Added, Same, Same, Same, Folded
        ]
    );
    assert_eq!(d.rows[4].text, "<p>10</p>");
    assert_eq!((d.rows[4].a_line, d.rows[5].b_line), (Some(10), Some(10)));
    assert_eq!(d.rows[10].count, 7);
    assert_eq!(d.changed_slides, None, "not a deck");
    assert!(!d.approximate);
    // Nothing written: the page and its history are as they were.
    assert_eq!(std::fs::read(dir.join("a.html")).unwrap(), before);
    let listed: FileVersionsResponse = h
        .get(&format!("/api/projects/{id}/files/a.html/versions"))
        .await
        .typed();
    assert_eq!(listed.versions.len(), 2);
}

#[tokio::test]
async fn a_version_diff_needs_two_known_versions() {
    let h = harness();
    let id = h.create_project("Diff ids").await;
    let (a, _) = two_versions(&h, &id, "<p>1</p>", "<p>2</p>").await;
    let base = format!("/api/projects/{id}/files/a.html/versions/diff");
    assert_eq!(h.get(&base).await.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        h.get(&format!("{base}?a={a}")).await.status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        h.get(&format!("{base}?a={a}&b=nope")).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        h.get(&format!(
            "/api/projects/{id}/files/b.html/versions/diff?a={a}&b={a}"
        ))
        .await
        .status,
        StatusCode::NOT_FOUND,
        "a version of another page is not this page's"
    );
    let post = h
        .send(
            Request::post(format!("{base}?a={a}&b={a}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(post.status, StatusCode::NOT_FOUND, "a diff is a GET");
}

#[tokio::test]
async fn a_decks_diff_names_the_slides_changed() {
    let h = harness();
    let id = h.create_project("Deck diff").await;
    let deck = |two: &str| {
        format!(
            "<!doctype html>\n<section class=\"slide\">one</section>\n<section class=\"slide\">{two}</section>\n<section class=\"slide\">three</section>\n"
        )
    };
    let (a, b) = two_versions(&h, &id, &deck("two"), &deck("TWO")).await;
    let d: od_contracts::VersionDiffResponse = h
        .get(&format!(
            "/api/projects/{id}/files/a.html/versions/diff?a={a}&b={b}"
        ))
        .await
        .typed();
    assert_eq!(d.changed_slides, Some(vec![1]));
    // The same version twice: nothing changed, one fold at most.
    let d: od_contracts::VersionDiffResponse = h
        .get(&format!(
            "/api/projects/{id}/files/a.html/versions/diff?a={a}&b={a}"
        ))
        .await
        .typed();
    assert_eq!((d.added, d.removed), (0, 0));
    assert_eq!(d.changed_slides, Some(vec![]));
}

/// #526: a 2 MB page diffs within its budget over HTTP, a few lines
/// changed, every line, or in a shape Myers cannot finish in time (it
/// gives up at its deadline and still answers a true diff). The time is
/// not held to a number of ms, as a shared runner's load sets it (CI took
/// 328 ms for "every line" against 60 ms on a Mac): it is held to
/// [`DIFF_BUDGET`] plus three times the slowest work that is not the
/// search, as measured in the same run ("every line": both versions read,
/// 5,000 rows built and sent). That mark is timed again right before each
/// try of each shape, so a load that comes or goes between them slows
/// both (the gate's `make check` once took "shuffled" to 389 ms against a
/// mark taken earlier, with a limit of 386 ms). Without its deadline the
/// last shape takes ten times its budget.
///
/// [`DIFF_BUDGET`]: od_server::version_diff::DIFF_BUDGET
#[tokio::test]
async fn a_two_megabyte_page_diffs_within_its_budget() {
    let h = harness();
    let line =
        |i: usize, tag: &str| format!("<div class=\"row\" data-i=\"{i}\">{tag} {i:08}</div>\n");
    let n = 2 * 1024 * 1024 / line(0, "row").len();
    let first: String = (0..n).map(|i| line(i, "row")).collect();
    assert!(first.len() >= 2 * 1024 * 1024 - 64);
    let few: String = (0..n)
        .map(|i| line(i, if i % 5000 == 7 { "changed" } else { "row" }))
        .collect();
    let every: String = (0..n).map(|i| line(i, "col")).collect();
    // A deck of 2 MB: its slides are split too, beside the diff.
    let deck = |page: &str| {
        let mut out = String::new();
        for (i, l) in page.lines().enumerate() {
            if i % 600 == 0 {
                out.push_str(if i == 0 { "" } else { "</section>\n" });
                out.push_str("<section class=\"slide\">\n");
            }
            out.push_str(l);
            out.push('\n');
        }
        out + "</section>\n"
    };
    let deck_few = deck(&few);
    let (first_deck, slides) = (deck(&first), deck_few.matches("class=\"slide\"").count());
    assert!(slides > 20, "{slides} slides");
    // Two lines in an order of chance, a different one in each version:
    // the fewest changes are many and far apart, the search long.
    let shuffled = |seed: u64| {
        let mut x = seed;
        (0..2 * 1024 * 1024 / 9)
            .map(|_| {
                x = x
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                if x >> 63 == 0 {
                    "<p>a</p>\n"
                } else {
                    "<p>b</p>\n"
                }
            })
            .collect::<String>()
    };
    let (shuffled_a, shuffled_b) = (shuffled(1), shuffled(2));
    // The "every line" request, timed before each try of every shape.
    let mut mark_req: Option<(axum::Router, String)> = None;
    for (name, first, second, deck) in [
        ("every line", &first, every, false),
        ("a few lines", &first, few, false),
        ("a deck", &first_deck, deck_few, true),
        ("shuffled", &shuffled_a, shuffled_b, false),
    ] {
        let id = h.create_project(name).await;
        let (a, b) = two_versions(&h, &id, first, &second).await;
        let url = format!("/api/projects/{id}/files/a.html/versions/diff?a={a}&b={b}");
        // One router for every call: the harness builds one a request,
        // which alone takes about 120 ms in a test build.
        let app = router(h.state.clone());
        let get = || Request::get(url.as_str()).body(Body::empty()).unwrap();
        assert_eq!(
            app.clone().oneshot(get()).await.unwrap().status(),
            StatusCode::OK
        );
        let (mark_app, mark_url) = mark_req
            .get_or_insert_with(|| (app.clone(), url.clone()))
            .clone();
        let time_mark = || async {
            let started = std::time::Instant::now();
            let res = mark_app
                .clone()
                .oneshot(Request::get(mark_url.as_str()).body(Body::empty()).unwrap())
                .await
                .unwrap();
            let _ = res.into_body().collect().await.unwrap();
            started.elapsed()
        };
        // The fastest of three, each against the mark timed just before
        // it: a pause of the runner's own is not the diff's.
        let mut took = std::time::Duration::MAX;
        let mut limit = std::time::Duration::MAX;
        let mut over = std::time::Duration::MAX;
        let mut d = None;
        for _ in 0..3 {
            let mark = time_mark().await;
            let started = std::time::Instant::now();
            let res = app.clone().oneshot(get()).await.unwrap();
            let status = res.status();
            let body = res.into_body().collect().await.unwrap().to_bytes();
            let this = started.elapsed();
            let this_limit = od_server::version_diff::DIFF_BUDGET + mark * 3;
            // The try nearest its own limit (or furthest under it).
            let this_over = this.saturating_sub(this_limit);
            if this_over < over || (this_over == over && this < took) {
                (took, limit, over) = (this, this_limit, this_over);
            }
            assert_eq!(status, StatusCode::OK);
            d = Some(serde_json::from_slice::<od_contracts::VersionDiffResponse>(&body).unwrap());
        }
        let d = d.unwrap();
        assert!(d.added > 0 && d.removed > 0, "{name}");
        assert_eq!(d.changed_slides.is_some(), deck, "{name}");
        // Not `approximate`: it says the search took its budget, which a
        // loaded runner can make true of any case.
        assert!(
            d.rows.len() <= od_server::version_diff::MAX_ROWS + 1,
            "{name}"
        );
        eprintln!(
            "{name}: {} rows in {took:?} (limit {limit:?})",
            d.rows.len()
        );
        assert!(took <= limit, "{name}: {took:?} (limit {limit:?})");
    }
}

/// #526: the compare view's frame gets the bridge and the compare script;
/// a page too large for them comes as it is.
#[tokio::test]
async fn a_version_for_the_compare_view_carries_the_bridge() {
    let h = harness();
    let id = h.create_project("Compare frame").await;
    let big = format!("<p>{}</p>", "x".repeat(od_preview::MAX_INJECT_BYTES));
    let (small, large) = two_versions(&h, &id, "<!doctype html><p>hi</p>", &big).await;
    let url = |v: &str, q: &str| format!("/api/projects/{id}/files/a.html/versions/{v}{q}");
    let plain: od_contracts::VersionContentResponse = h.get(&url(&small, "")).await.typed();
    assert_eq!(plain.content, "<!doctype html><p>hi</p>");
    assert!(!plain.bridged);
    let framed: od_contracts::VersionContentResponse =
        h.get(&url(&small, "?compare=1")).await.typed();
    assert!(framed.bridged);
    assert!(
        framed
            .content
            .starts_with("<!doctype html><script data-od-bridge>")
    );
    assert!(framed.content.contains("<script data-od-compare>"));
    assert!(framed.content.ends_with("<p>hi</p>"));
    let too_big: od_contracts::VersionContentResponse =
        h.get(&url(&large, "?compare=1")).await.typed();
    assert!(!too_big.bridged);
    assert_eq!(too_big.content, big);
}
