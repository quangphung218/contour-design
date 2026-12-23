//! Files panel routes: folders, a ZIP of selected files, save as template.

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use od_server::router;
use serde_json::json;
use std::io::Read;
use tower::ServiceExt;

use crate::common;

use common::{call, json_of, state_in as state};

/// A project with `files` (name, content) written through the API.
async fn project(app: &Router, files: &[(&str, &str)]) -> String {
    let (s, b) = call(
        app,
        "POST",
        "/api/projects",
        Some(json!({"name": "Tea Shop"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{}", String::from_utf8_lossy(&b));
    let id = json_of(&b)["project"]["id"].as_str().unwrap().to_owned();
    for (name, content) in files {
        let (s, b) = call(
            app,
            "POST",
            &format!("/api/projects/{id}/files"),
            Some(json!({"name": name, "content": content})),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{}", String::from_utf8_lossy(&b));
    }
    id
}

#[tokio::test]
async fn folders_are_created_listed_and_deleted_with_their_files() {
    let tmp = tempfile::tempdir().unwrap();
    let app = router(state(tmp.path()));
    let id = project(&app, &[("index.html", "<h1>hi</h1>"), ("docs/a.md", "# A")]).await;

    let (s, b) = call(
        &app,
        "POST",
        &format!("/api/projects/{id}/folders"),
        Some(json!({"path": "assets/Brand Kit"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{}", String::from_utf8_lossy(&b));
    assert_eq!(json_of(&b)["folder"], "assets/Brand-Kit");

    let (_, b) = call(&app, "GET", &format!("/api/projects/{id}/folders"), None).await;
    assert_eq!(
        json_of(&b)["folders"],
        json!(["assets", "assets/Brand-Kit", "docs"])
    );

    // A file name is taken; escapes and app state are refused.
    let (s, _) = call(
        &app,
        "POST",
        &format!("/api/projects/{id}/folders"),
        Some(json!({"path": "index.html"})),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT);
    let (s, _) = call(
        &app,
        "POST",
        &format!("/api/projects/{id}/folders"),
        Some(json!({"path": "../up"})),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = call(
        &app,
        "DELETE",
        &format!("/api/projects/{id}/folders/.od"),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    let (s, _) = call(
        &app,
        "DELETE",
        &format!("/api/projects/{id}/folders/docs"),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let (_, b) = call(&app, "GET", &format!("/api/projects/{id}/files"), None).await;
    let listed = json_of(&b);
    let names: Vec<&str> = listed["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert!(!names.iter().any(|n| n.starts_with("docs/")), "{names:?}");
    let (s, _) = call(
        &app,
        "DELETE",
        &format!("/api/projects/{id}/folders/docs"),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

/// A delete goes to the trash (#449); where none takes it, a 409
/// `TRASH_UNAVAILABLE` with nothing changed, and `?permanent=true` (the
/// user's answer) deletes for good.
#[tokio::test]
async fn deletes_go_to_the_trash_or_ask_before_going_for_good() {
    let tmp = tempfile::tempdir().unwrap();
    let app = router(state(tmp.path()));
    let id = project(&app, &[("index.html", "<h1>hi</h1>"), ("docs/a.md", "# A")]).await;
    let dir = tmp.path().join("data/projects").join(&id);
    let bin = od_fs::trash::FolderBin::new(tmp.path().join("data").join(od_store::TEST_TRASH));
    for path in ["files/index.html", "folders/docs"] {
        let (s, b) = call(&app, "DELETE", &format!("/api/projects/{id}/{path}"), None).await;
        assert_eq!(s, StatusCode::OK, "{path}: {}", String::from_utf8_lossy(&b));
    }
    assert!(!dir.join("index.html").exists());
    assert!(bin.find("index.html").is_some());
    assert!(bin.find("docs").unwrap().join("a.md").is_file());
    let (s, _) = call(&app, "DELETE", &format!("/api/projects/{id}"), None).await;
    assert_eq!(s, StatusCode::OK);
    assert!(!dir.exists());
    assert!(bin.find(&id).unwrap().is_dir());

    let tmp = tempfile::tempdir().unwrap();
    let app = router(common::state_in_with_bin(
        tmp.path(),
        std::sync::Arc::new(od_fs::trash::NoBin),
    ));
    let id = project(&app, &[("index.html", "<h1>hi</h1>"), ("docs/a.md", "# A")]).await;
    let dir = tmp.path().join("data/projects").join(&id);
    for path in [
        format!("/api/projects/{id}/files/index.html"),
        format!("/api/projects/{id}/folders/docs"),
        format!("/api/projects/{id}"),
    ] {
        let (s, b) = call(&app, "DELETE", &path, None).await;
        assert_eq!(s, StatusCode::CONFLICT, "{path}");
        assert_eq!(json_of(&b)["error"]["code"], "TRASH_UNAVAILABLE", "{path}");
    }
    assert!(dir.join("index.html").is_file());
    assert!(dir.join("docs/a.md").is_file());
    for path in [
        format!("/api/projects/{id}/files/index.html?permanent=true"),
        format!("/api/projects/{id}/folders/docs?permanent=true"),
        format!("/api/projects/{id}?permanent=true"),
    ] {
        let (s, b) = call(&app, "DELETE", &path, None).await;
        assert_eq!(s, StatusCode::OK, "{path}: {}", String::from_utf8_lossy(&b));
    }
    assert!(!dir.exists());
}

// Symlinks are part of what must survive a move, so Unix only.
#[cfg(unix)]
#[tokio::test]
async fn a_moved_folder_keeps_everything_in_it() {
    let tmp = tempfile::tempdir().unwrap();
    let app = router(state(tmp.path()));
    let id = project(
        &app,
        &[("site/index.html", "<h1>hi</h1>"), ("archive/a.md", "# A")],
    )
    .await;
    // What the files list never shows: hidden files, ignored trees, empty
    // folders, symlinks (kept as links, not followed).
    let dir = tmp.path().join("data/projects").join(&id);
    std::fs::write(dir.join("site/.env"), "SECRET=1").unwrap();
    std::fs::create_dir_all(dir.join("site/dist")).unwrap();
    std::fs::write(dir.join("site/dist/app.js"), "go()").unwrap();
    std::fs::create_dir_all(dir.join("site/node_modules/x")).unwrap();
    std::fs::write(dir.join("site/node_modules/x/i.js"), "x").unwrap();
    std::fs::create_dir_all(dir.join("site/empty")).unwrap();
    std::os::unix::fs::symlink("index.html", dir.join("site/link")).unwrap();

    let (s, b) = call(
        &app,
        "POST",
        &format!("/api/projects/{id}/move-folder"),
        Some(json!({"from": "site", "to": "archive/site"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{}", String::from_utf8_lossy(&b));
    assert_eq!(json_of(&b), json!({"folder": "archive/site", "files": 1}));
    assert!(!dir.join("site").exists());
    let moved = dir.join("archive/site");
    for (path, text) in [
        ("index.html", "<h1>hi</h1>"),
        (".env", "SECRET=1"),
        ("dist/app.js", "go()"),
        ("node_modules/x/i.js", "x"),
    ] {
        assert_eq!(
            std::fs::read_to_string(moved.join(path)).unwrap(),
            text,
            "{path}"
        );
    }
    assert!(moved.join("empty").is_dir());
    let link = std::fs::symlink_metadata(moved.join("link")).unwrap();
    assert!(link.file_type().is_symlink());
    // The page history moves with it.
    let (s, b) = call(
        &app,
        "GET",
        &format!("/api/projects/{id}/files/archive/site/index.html/versions"),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{}", String::from_utf8_lossy(&b));
    assert_eq!(
        json_of(&b)["versions"].as_array().unwrap().len(),
        1,
        "{b:?}"
    );

    let uri = format!("/api/projects/{id}/move-folder");
    let mv = |from: &str, to: &str| call(&app, "POST", &uri, Some(json!({"from": from, "to": to})));
    // A taken target, a folder into itself, hidden or missing sources and
    // escapes are refused, and nothing moves.
    std::fs::create_dir_all(dir.join("other")).unwrap();
    assert_eq!(mv("archive/site", "other").await.0, StatusCode::CONFLICT);
    assert_eq!(
        mv("archive", "archive/site/archive").await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        mv("archive/site/.env", "x").await.0,
        StatusCode::BAD_REQUEST
    );
    for hidden in [".site", "x/.site"] {
        assert_eq!(
            mv("archive/site", hidden).await.0,
            StatusCode::BAD_REQUEST,
            "{hidden}"
        );
    }
    assert_eq!(mv("archive/a.md", "b.md").await.0, StatusCode::NOT_FOUND);
    assert_eq!(mv("nope", "x").await.0, StatusCode::NOT_FOUND);
    assert_eq!(mv("archive/site", "../up").await.0, StatusCode::BAD_REQUEST);
    std::os::unix::fs::symlink("other", dir.join("alias")).unwrap();
    assert_eq!(mv("alias", "moved-alias").await.0, StatusCode::NOT_FOUND);
    assert!(dir.join("other").is_dir() && moved.join("dist/app.js").is_file());
}

#[tokio::test]
async fn a_selection_zip_holds_exactly_the_chosen_files() {
    let tmp = tempfile::tempdir().unwrap();
    let app = router(state(tmp.path()));
    let id = project(
        &app,
        &[
            ("index.html", "<p>1</p>"),
            ("css/a.css", "a{}"),
            ("b.txt", "b"),
        ],
    )
    .await;
    let req = Request::builder()
        .method("POST")
        .uri(format!("/api/projects/{id}/archive/selection"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({"files": ["css/a.css", "index.html", "index.html"]}).to_string(),
        ))
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let disposition = res.headers()[header::CONTENT_DISPOSITION]
        .to_str()
        .unwrap()
        .to_owned();
    assert!(disposition.contains("Tea Shop.zip"), "{disposition}");
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes.to_vec())).unwrap();
    let mut names: Vec<String> = zip.file_names().map(|n| n.unwrap().into_owned()).collect();
    names.sort();
    assert_eq!(names, ["css/a.css", "index.html"]);
    let mut css = String::new();
    zip.by_name("css/a.css")
        .unwrap()
        .read_to_string(&mut css)
        .unwrap();
    assert_eq!(css, "a{}");

    for (body, status) in [
        (json!({"files": []}), StatusCode::BAD_REQUEST),
        (json!({"files": ["missing.txt"]}), StatusCode::NOT_FOUND),
        (
            json!({"files": ["../data/app.sqlite"]}),
            StatusCode::BAD_REQUEST,
        ),
    ] {
        let (s, _) = call(
            &app,
            "POST",
            &format!("/api/projects/{id}/archive/selection"),
            Some(body.clone()),
        )
        .await;
        assert_eq!(s, status, "{body}");
    }
}

/// #662: a folder ticked in the files panel goes in whole, the folders the
/// panel does not list too, and what stays out is named.
#[tokio::test]
async fn a_selection_zip_takes_a_folder_whole() {
    let big = "b".repeat(2_000);
    let tmp = tempfile::tempdir().unwrap();
    let app = router(state(tmp.path()));
    let id = project(
        &app,
        &[
            ("index.html", "i"),
            ("site/index.html", "s"),
            ("site/vendor/a.css", "a{}"),
            ("site/node_modules/p/i.js", "x"),
            ("site2/b.css", "b{}"),
            ("big/b.txt", big.as_str()),
        ],
    )
    .await;
    let zip = |files: serde_json::Value| {
        let app = app.clone();
        let req = Request::builder()
            .method("POST")
            .uri(format!("/api/projects/{id}/archive/selection"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({ "files": files, "maxBytes": 1_000 }).to_string(),
            ))
            .unwrap();
        async move { app.oneshot(req).await.unwrap() }
    };
    // A file ticked beside its folder goes in once.
    let res = zip(json!(["site/", "site/index.html", "index.html"])).await;
    assert_eq!(res.status(), StatusCode::OK);
    let left = res.headers()[od_contracts::left_out::HEADER]
        .to_str()
        .unwrap()
        .to_owned();
    assert_eq!(left, "total=1; files=site/node_modules");
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let zip_file = zip::ZipArchive::new(std::io::Cursor::new(bytes.to_vec())).unwrap();
    let names: Vec<String> = zip_file
        .file_names()
        .map(|n| n.unwrap().into_owned())
        .collect();
    assert_eq!(
        names,
        ["index.html", "site/index.html", "site/vendor/a.css"]
    );
    for (files, status) in [
        (json!(["nope/"]), StatusCode::NOT_FOUND),
        (json!(["index.html/"]), StatusCode::NOT_FOUND),
        (json!(["../"]), StatusCode::BAD_REQUEST),
        (json!(["../x/"]), StatusCode::BAD_REQUEST),
        (json!([".open-design/"]), StatusCode::BAD_REQUEST),
        // Over the limit sent with it, by a folder or a file ticked.
        (json!(["big/"]), StatusCode::PAYLOAD_TOO_LARGE),
        (json!(["big/b.txt"]), StatusCode::PAYLOAD_TOO_LARGE),
    ] {
        assert_eq!(zip(files.clone()).await.status(), status, "{files}");
    }

    // An empty folder holds nothing; a link out of the project is named,
    // and nothing behind it goes in.
    let dir = tmp.path().join("data/projects").join(&id);
    std::fs::create_dir(dir.join("empty")).unwrap();
    let mut cells = vec![("empty/", None)];
    #[cfg(unix)]
    {
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(outside.join("sub")).unwrap();
        std::fs::write(outside.join("sub/secret.txt"), "s").unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("linked")).unwrap();
        cells.push(("linked/", Some("total=1; files=linked")));
        cells.push(("linked/sub/", Some("total=1; files=linked")));
    }
    for (folder, left) in cells {
        let res = zip(json!([folder])).await;
        assert_eq!(res.status(), StatusCode::OK, "{folder}");
        let named = res.headers().get(od_contracts::left_out::HEADER);
        assert_eq!(named.map(|v| v.to_str().unwrap()), left, "{folder}");
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        let zip_file = zip::ZipArchive::new(std::io::Cursor::new(bytes.to_vec())).unwrap();
        assert_eq!(zip_file.len(), 0, "{folder}");
    }
}

/// Asks for a ZIP: a `GET` of `/archive`, or a `POST` of the selection.
#[cfg(unix)]
async fn zip_of(
    app: &Router,
    id: &str,
    files: Option<serde_json::Value>,
) -> axum::response::Response {
    let req = Request::builder();
    let req = match files {
        None => req
            .uri(format!("/api/projects/{id}/archive"))
            .body(Body::empty()),
        Some(files) => req
            .method("POST")
            .uri(format!("/api/projects/{id}/archive/selection"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json!({ "files": files }).to_string())),
    };
    app.clone().oneshot(req.unwrap()).await.unwrap()
}

/// What the ZIP says it leaves out, and its files with their text.
#[cfg(unix)]
async fn unzip(res: axum::response::Response) -> (String, Vec<(String, String)>) {
    assert_eq!(res.status(), StatusCode::OK);
    let left = res.headers().get(od_contracts::left_out::HEADER);
    let left = left.map_or("", |v| v.to_str().unwrap()).to_owned();
    // Not cut: the body ends, and the ZIP has its directory.
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes.to_vec())).unwrap();
    let mut files = Vec::new();
    for i in 0..zip.len() {
        let mut file = zip.by_index(i).unwrap();
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).unwrap();
        let name = file.name().unwrap().into_owned();
        files.push((name, String::from_utf8_lossy(&bytes).into_owned()));
    }
    (left, files)
}

/// A folder and a file this user cannot read are named before the first
/// byte, and the ZIP holds the rest, whole.
#[cfg(unix)]
#[tokio::test]
async fn a_zip_names_what_it_cannot_read_and_is_whole() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let app = router(state(tmp.path()));
    let files = [
        ("index.html", "i"),
        ("build/app.js", "a"),
        ("build/x.js", "x"),
        ("build/pgdata/base", "b"),
    ];
    let id = project(&app, &files).await;
    let dir = tmp.path().join("data/projects").join(&id);
    let mode = |m| {
        for name in ["build/x.js", "build/pgdata"] {
            let to = std::fs::Permissions::from_mode(m);
            std::fs::set_permissions(dir.join(name), to).unwrap();
        }
    };
    let both = "total=2; files=build/pgdata,build/x.js";
    for (files, left, names) in [
        (None, both, &["build/app.js", "index.html"][..]),
        (Some(json!(["build/"])), both, &["build/app.js"]),
        // Ticked with its folder, and in a folder that cannot be opened.
        (
            Some(json!(["build/", "build/x.js"])),
            both,
            &["build/app.js"],
        ),
        (
            Some(json!(["build/pgdata/base", "index.html"])),
            "total=1; files=build/pgdata/base",
            &["index.html"],
        ),
    ] {
        mode(0o000);
        let res = zip_of(&app, &id, files.clone()).await;
        let (said, held) = unzip(res).await;
        mode(0o755);
        assert_eq!(said, left, "{files:?}");
        let held: Vec<&str> = held.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(held, names, "{files:?}");
    }
}

/// A file, or the folder it is in, made a link out of the project while the
/// client reads the ZIP: nothing behind the link is sent, and the ZIP itself
/// names it (its header is sent already).
#[cfg(unix)]
#[tokio::test]
async fn a_link_put_in_while_the_zip_is_read_sends_nothing_from_outside() {
    let tmp = tempfile::tempdir().unwrap();
    let app = router(state(tmp.path()));
    let outside = tmp.path().join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("z.css"), "SECRET").unwrap();
    for selection in [false, true] {
        let files = [
            ("css/z.css", "plain"),
            ("top.css", "plain"),
            ("z.html", "z"),
        ];
        let id = project(&app, &files).await;
        let dir = tmp.path().join("data/projects").join(&id);
        // First in the ZIP, stored as it is: larger than what waits to be
        // sent, so the next file is not opened before the body is read.
        std::fs::write(dir.join("a.png"), vec![0; 8 << 20]).unwrap();
        let ask = selection.then(|| json!(["a.png", "css/", "top.css", "z.html"]));
        let res = zip_of(&app, &id, ask).await;
        std::fs::remove_file(dir.join("top.css")).unwrap();
        std::os::unix::fs::symlink(outside.join("z.css"), dir.join("top.css")).unwrap();
        std::fs::remove_dir_all(dir.join("css")).unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("css")).unwrap();
        let (_, held) = unzip(res).await;
        assert!(held.iter().all(|(_, text)| text != "SECRET"), "{selection}");
        let names: Vec<&str> = held.iter().map(|(n, _)| n.as_str()).collect();
        let note = od_export::archive::NOT_IN_ZIP;
        assert_eq!(names, ["a.png", "z.html", note], "{selection}");
        assert!(held[2].1.ends_with("\ncss/z.css\ntop.css\n"), "{held:?}");
    }
}

/// Linux: a folder whose name is no UTF-8 has no path that opens its files:
/// it is named, not dropped without a word.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_zip_names_a_folder_whose_name_is_no_utf8() {
    use std::os::unix::ffi::OsStrExt;
    let tmp = tempfile::tempdir().unwrap();
    let app = router(state(tmp.path()));
    let id = project(&app, &[("vendor/ok.css", "ok")]).await;
    let dir = tmp.path().join("data/projects").join(&id);
    let folder = dir
        .join("vendor")
        .join(std::ffi::OsStr::from_bytes(b"d\xff"));
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("a.css"), "x").unwrap();
    for ask in [None, Some(json!(["vendor/"]))] {
        let res = zip_of(&app, &id, ask).await;
        let left = res.headers()[od_contracts::left_out::HEADER].clone();
        let left = od_contracts::left_out::LeftOut::parse(left.to_str().unwrap()).unwrap();
        assert_eq!(left.paths, ["vendor/d\u{fffd}"]);
        let (_, held) = unzip(res).await;
        assert_eq!(held, [("vendor/ok.css".to_owned(), "ok".to_owned())]);
    }
}

#[tokio::test]
async fn a_saved_template_shows_in_the_catalogue() {
    let tmp = tempfile::tempdir().unwrap();
    let app = router(state(tmp.path()));
    let id = project(
        &app,
        &[
            ("index.html", "<link rel=stylesheet href=s.css><h1>Tea</h1>"),
            ("s.css", "h1{color:red}"),
        ],
    )
    .await;
    let save =
        |name: &str| json!({"name": name, "description": "Warm landing", "fileName": "index.html"});
    let (s, b) = call(
        &app,
        "POST",
        &format!("/api/projects/{id}/save-template"),
        Some(save("Tea Landing")),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{}", String::from_utf8_lossy(&b));
    assert_eq!(json_of(&b)["id"], "my-tea-landing");
    // The same name again gets its own id.
    let (_, b) = call(
        &app,
        "POST",
        &format!("/api/projects/{id}/save-template"),
        Some(save("Tea Landing")),
    )
    .await;
    assert_eq!(json_of(&b)["id"], "my-tea-landing-2");

    let dir = tmp.path().join("data/design-templates/my-tea-landing");
    let example = std::fs::read_to_string(dir.join("example.html")).unwrap();
    // One file: the stylesheet is inlined (`h1{color:red}` in base64).
    assert!(
        example.contains("aDF7Y29sb3I6cmVkfQ=="),
        "styles bundled: {example}"
    );

    let (_, b) = call(&app, "GET", "/api/design-templates", None).await;
    let text = String::from_utf8_lossy(&b);
    assert!(text.contains("my-tea-landing"), "{text}");
    assert!(text.contains("Warm landing"), "{text}");

    let (s, _) = call(
        &app,
        "POST",
        &format!("/api/projects/{id}/save-template"),
        Some(json!({"name": " ", "fileName": "index.html"})),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = call(
        &app,
        "POST",
        &format!("/api/projects/{id}/save-template"),
        Some(json!({"name": "x", "fileName": "nope.html"})),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn content_is_replaced_at_the_exact_path() {
    let tmp = tempfile::tempdir().unwrap();
    let app = router(state(tmp.path()));
    let id = project(&app, &[]).await;
    // A name the sanitizer would rewrite, as an agent may write it.
    let dir = tmp.path().join(format!("data/projects/{id}"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("My Deck.html"), "<p>1</p>").unwrap();
    std::fs::write(dir.join("Brief notes.md"), "# Old").unwrap();

    let put = |path: &str, body: &str| {
        Request::builder()
            .method("PUT")
            .uri(format!("/api/projects/{id}/content/{path}"))
            .header(header::IF_MATCH, "*")
            .body(Body::from(body.to_owned()))
            .unwrap()
    };
    let res = app
        .clone()
        .oneshot(put("Brief%20notes.md", "# New"))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        std::fs::read_to_string(dir.join("Brief notes.md")).unwrap(),
        "# New"
    );

    let res = app
        .clone()
        .oneshot(put("My%20Deck.html?label=Speaker%20notes", "<p>2</p>"))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        std::fs::read_to_string(dir.join("My Deck.html")).unwrap(),
        "<p>2</p>"
    );
    assert!(!dir.join("My-Deck.html").exists(), "no sanitized copy");
    let (_, b) = call(
        &app,
        "GET",
        &format!("/api/projects/{id}/files/My%20Deck.html/versions"),
        None,
    )
    .await;
    let text = String::from_utf8_lossy(&b);
    assert!(text.contains("Speaker notes"), "{text}");

    // Only existing files: new ones go through POST files.
    let res = app.clone().oneshot(put("new.md", "x")).await.unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert!(!dir.join("new.md").exists());
    let res = app
        .clone()
        .oneshot(put("..%2Fescape.md", "x"))
        .await
        .unwrap();
    assert!(res.status().is_client_error());
}

/// `GET content/<path>`: status, `ETag` (unquoted), body.
async fn open_content(app: &Router, id: &str, path: &str) -> (StatusCode, Option<String>, Vec<u8>) {
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/projects/{id}/content/{path}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = res.status();
    let tag = res
        .headers()
        .get(header::ETAG)
        .map(|v| v.to_str().unwrap().trim_matches('"').to_owned());
    let body = res.into_body().collect().await.unwrap().to_bytes().to_vec();
    (status, tag, body)
}

/// `PUT content/<path>` of `body` with `if_match` (none: no header).
async fn save_content(
    app: &Router,
    id: &str,
    path: &str,
    body: &str,
    if_match: Option<&str>,
) -> axum::response::Response {
    let mut req = Request::builder()
        .method("PUT")
        .uri(format!("/api/projects/{id}/content/{path}"));
    if let Some(tag) = if_match {
        req = req.header(header::IF_MATCH, format!("\"{tag}\""));
    }
    app.clone()
        .oneshot(req.body(Body::from(body.to_owned())).unwrap())
        .await
        .unwrap()
}

fn sha(bytes: &[u8]) -> String {
    od_server::cas::tag_of(bytes)
}

/// #438: the Markdown editor opened `notes.md`; another window (or the
/// agent) saved it meanwhile; the editor's save of its older copy is
/// refused and the other text stays. Opened again, its save goes.
#[tokio::test]
async fn a_content_save_over_a_file_changed_since_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let app = router(state(tmp.path()));
    let id = project(&app, &[("notes.md", "# Notes\n\nline one\n")]).await;
    let file = tmp.path().join(format!("data/projects/{id}/notes.md"));

    let (s, tag, body) = open_content(&app, &id, "notes.md").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(body, b"# Notes\n\nline one\n");
    let tag = tag.expect("an ETag");
    assert_eq!(tag, sha(&body), "the tag of the bytes shown");

    // Window B saves first, from the same copy.
    let res = save_content(
        &app,
        &id,
        "notes.md",
        "# Notes\n\nline one\nWINDOW-B important\n",
        Some(&tag),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let b_tag = res
        .headers()
        .get(header::ETAG)
        .unwrap()
        .to_str()
        .unwrap()
        .trim_matches('"')
        .to_owned();
    assert_eq!(
        b_tag,
        sha(b"# Notes\n\nline one\nWINDOW-B important\n"),
        "the tag of what was written"
    );

    // Window A's autosave of its older copy: refused, nothing written.
    let res = save_content(
        &app,
        &id,
        "notes.md",
        "# Notes\n\nline one\n WINDOW-A",
        Some(&tag),
    )
    .await;
    assert_eq!(res.status(), StatusCode::PRECONDITION_FAILED);
    assert!(
        res.headers().get("x-od-kept-as").is_none(),
        "no copy unless asked"
    );
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "# Notes\n\nline one\nWINDOW-B important\n"
    );

    // Reload: the new copy and its tag; a save from it goes.
    let (_, tag, _) = open_content(&app, &id, "notes.md").await;
    assert_eq!(tag.as_deref(), Some(b_tag.as_str()));
    let res = save_content(&app, &id, "notes.md", "both", tag.as_deref()).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "both");

    // An agent's shell writes the file outside the daemon: refused too.
    std::fs::write(&file, "agent").unwrap();
    let res = save_content(&app, &id, "notes.md", "mine", tag.as_deref()).await;
    assert_eq!(res.status(), StatusCode::PRECONDITION_FAILED);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "agent");

    // Save anyway (`*`) writes over whatever is there.
    let res = save_content(&app, &id, "notes.md", "mine", Some("*")).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "mine");

    // Spelled in another case, the save compares the file on disk.
    let res = save_content(&app, &id, "Notes.md", "case", Some(&sha(b"mine"))).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "case");
}

/// No `If-Match` is a 428 with nothing written; a file gone is a 404,
/// "Save anyway" too; a page's save from an older copy is a 412.
#[tokio::test]
async fn a_content_save_needs_a_tag_and_an_existing_file() {
    let tmp = tempfile::tempdir().unwrap();
    let app = router(state(tmp.path()));
    let id = project(&app, &[("a.md", "A"), ("page.html", "<p>1</p>")]).await;
    let dir = tmp.path().join(format!("data/projects/{id}"));

    let res = save_content(&app, &id, "a.md", "blind", None).await;
    assert_eq!(res.status(), StatusCode::PRECONDITION_REQUIRED);
    assert_eq!(std::fs::read_to_string(dir.join("a.md")).unwrap(), "A");

    std::fs::remove_file(dir.join("a.md")).unwrap();
    let res = save_content(&app, &id, "a.md", "back", Some("*")).await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert!(!dir.join("a.md").exists(), "a save never makes a file");
    let (s, _, _) = open_content(&app, &id, "a.md").await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    let (_, tag, _) = open_content(&app, &id, "page.html").await;
    std::fs::write(dir.join("page.html"), "<p>agent</p>").unwrap();
    let res = save_content(&app, &id, "page.html", "<p>notes</p>", tag.as_deref()).await;
    assert_eq!(res.status(), StatusCode::PRECONDITION_FAILED);
    assert_eq!(
        std::fs::read_to_string(dir.join("page.html")).unwrap(),
        "<p>agent</p>"
    );
}

/// A save made as the editor goes (`onConflict=copy`) that finds the file
/// changed keeps its text as a new file beside it, named in `x-od-kept-as`,
/// never over a file there; the file changed stays as it is.
#[tokio::test]
async fn a_save_refused_as_the_editor_goes_keeps_its_text_beside_the_file() {
    let tmp = tempfile::tempdir().unwrap();
    let app = router(state(tmp.path()));
    let id = project(
        &app,
        &[("docs/ghi chú.md", "old"), ("s/a.sketch.json", "{}")],
    )
    .await;
    let dir = tmp.path().join(format!("data/projects/{id}"));
    let stale = sha(b"old");
    std::fs::write(dir.join("docs/ghi chú.md"), "agent").unwrap();

    for (n, want) in [
        (1, "docs/ghi chú (unsaved copy).md"),
        (2, "docs/ghi chú (unsaved copy 2).md"),
    ] {
        let text = format!("typed {n}");
        let res = save_content(
            &app,
            &id,
            "docs/ghi%20ch%C3%BA.md?onConflict=copy",
            &text,
            Some(&stale),
        )
        .await;
        assert_eq!(res.status(), StatusCode::PRECONDITION_FAILED);
        let kept = res
            .headers()
            .get("x-od-kept-as")
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let kept = percent_decode(&kept);
        assert_eq!(kept, want);
        assert_eq!(std::fs::read_to_string(dir.join(&kept)).unwrap(), text);
    }
    assert_eq!(
        std::fs::read_to_string(dir.join("docs/ghi chú.md")).unwrap(),
        "agent"
    );

    // A sketch's copy is still a sketch.
    std::fs::write(dir.join("s/a.sketch.json"), "{\"v\":2}").unwrap();
    let res = save_content(
        &app,
        &id,
        "s/a.sketch.json?onConflict=copy",
        "{\"v\":1}",
        Some(&sha(b"{}")),
    )
    .await;
    assert_eq!(res.status(), StatusCode::PRECONDITION_FAILED);
    assert_eq!(
        std::fs::read_to_string(dir.join("s/a (unsaved copy).sketch.json")).unwrap(),
        "{\"v\":1}"
    );

    // A save that goes keeps no copy.
    let res = save_content(
        &app,
        &id,
        "s/a.sketch.json?onConflict=copy",
        "{}",
        Some(&sha(b"{\"v\":2}")),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert!(!dir.join("s/a (unsaved copy 2).sketch.json").exists());
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            out.push(u8::from_str_radix(&s[i + 1..i + 3], 16).unwrap());
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap()
}

/// What an editor opens is text, never run as a page; a link (an agent's
/// shell can make one) is never saved through, and a FIFO never holds the
/// open or the save.
#[tokio::test]
async fn content_opens_as_text_and_never_writes_through_a_link_or_waits_on_a_fifo() {
    let tmp = tempfile::tempdir().unwrap();
    let app = router(state(tmp.path()));
    let id = project(
        &app,
        &[("page.html", "<script>x()</script>"), ("real.md", "real")],
    )
    .await;
    let dir = tmp.path().join(format!("data/projects/{id}"));

    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/projects/{id}/content/page.html"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let h = res.headers();
    assert_eq!(h[header::CONTENT_TYPE], "text/plain; charset=utf-8");
    assert_eq!(h[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    assert!(h.get(header::CONTENT_SECURITY_POLICY).is_some());

    // Past what an editor opens: refused, never read whole into the answer.
    let big = vec![b'a'; usize::try_from(od_store::files::MAX_EDIT_BYTES).unwrap() + 1];
    std::fs::write(dir.join("big.md"), &big).unwrap();
    let (s, _, _) = open_content(&app, &id, "big.md").await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(dir.join("real.md"), dir.join("link.md")).unwrap();
        // Reads may follow a link inside the project (as `raw`); the save
        // never writes through it.
        let (s, _, _) = open_content(&app, &id, "link.md").await;
        assert_eq!(s, StatusCode::OK);
        let res = save_content(&app, &id, "link.md", "through", Some("*")).await;
        assert!(res.status().is_client_error());
        assert_eq!(
            std::fs::read_to_string(dir.join("real.md")).unwrap(),
            "real"
        );

        nix::unistd::mkfifo(&dir.join("pipe.md"), nix::sys::stat::Mode::S_IRWXU).unwrap();
        let open = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            open_content(&app, &id, "pipe.md"),
        );
        let (s, _, _) = open.await.expect("a FIFO never holds the read");
        assert!(s.is_client_error(), "{s}");
        let save = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            save_content(&app, &id, "pipe.md", "x", Some("*")),
        );
        assert!(
            save.await
                .expect("a FIFO never holds the save")
                .status()
                .is_client_error()
        );
    }
}

#[tokio::test]
async fn office_files_show_their_text() {
    use std::io::Write;
    let tmp = tempfile::tempdir().unwrap();
    let app = router(state(tmp.path()));
    let id = project(&app, &[]).await;
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    zip.start_file(
        "ppt/slides/slide1.xml",
        zip::write::SimpleFileOptions::default(),
    )
    .unwrap();
    zip.write_all(b"<p:sld><a:p><a:r><a:t>Hello tea</a:t></a:r></a:p></p:sld>")
        .unwrap();
    let pptx = zip.finish().unwrap().into_inner();
    let dir = tmp.path().join(format!("data/projects/{id}"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("Pitch deck.pptx"), &pptx).unwrap();
    std::fs::write(dir.join("broken.docx"), b"not a zip").unwrap();
    std::fs::write(dir.join("notes.txt"), b"x").unwrap();

    let (s, b) = call(
        &app,
        "GET",
        &format!("/api/projects/{id}/office-text/Pitch%20deck.pptx"),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{}", String::from_utf8_lossy(&b));
    assert_eq!(
        json_of(&b),
        json!({"kind": "presentation", "sections": [{"title": "1", "text": "Hello tea"}]})
    );
    for (path, status) in [
        ("broken.docx", StatusCode::UNPROCESSABLE_ENTITY),
        ("notes.txt", StatusCode::BAD_REQUEST),
        ("missing.xlsx", StatusCode::NOT_FOUND),
    ] {
        let (s, b) = call(
            &app,
            "GET",
            &format!("/api/projects/{id}/office-text/{path}"),
            None,
        )
        .await;
        assert_eq!(s, status, "{path}");
        // #441: a broken package has a code of its own; the zip library's
        // words stay in `message`, never shown as the reason.
        if path == "broken.docx" {
            assert_eq!(json_of(&b)["error"]["code"], "OFFICE_UNREADABLE");
        }
    }
    // A file past 64 MB is not read: its own code, with its name and the
    // limit the UI words it with (sparse, so the test writes no 64 MB).
    std::fs::File::create(dir.join("huge.xlsx"))
        .unwrap()
        .set_len(64 * 1024 * 1024 + 1)
        .unwrap();
    let (s, b) = call(
        &app,
        "GET",
        &format!("/api/projects/{id}/office-text/huge.xlsx"),
        None,
    )
    .await;
    assert_eq!(
        s,
        StatusCode::BAD_REQUEST,
        "{}",
        String::from_utf8_lossy(&b)
    );
    let e = &json_of(&b)["error"];
    assert_eq!(e["code"], "FILE_TOO_LARGE", "{e}");
    assert_eq!(
        (&e["params"]["name"], &e["params"]["maxMb"]),
        (&json!("huge.xlsx"), &json!("64")),
        "{e}"
    );
}

/// The agent writes the file (its shell: no lock of the store) once the
/// save's bytes are ready and before they are moved into place: the tag
/// is checked again on what it wrote, so the save made as the editor goes
/// is a 412 that keeps its text beside the file, never one written over
/// the agent's.
#[tokio::test]
async fn a_save_raced_by_an_agents_write_keeps_its_text_beside_the_file() {
    let tmp = tempfile::tempdir().unwrap();
    let app = router(state(tmp.path()));
    let id = project(&app, &[("a.md", "old"), ("page.html", "<p>old</p>")]).await;
    let dir = tmp.path().join(format!("data/projects/{id}"));
    for (name, agent) in [("a.md", "agent"), ("page.html", "<p>agent</p>")] {
        let (_, tag, _) = open_content(&app, &id, name).await;
        let path = dir.join(name);
        let at = path.clone();
        od_store::files::agent_hook::arm(&path, 1, move || std::fs::write(&at, agent).unwrap());
        let res = save_content(
            &app,
            &id,
            &format!("{name}?onConflict=copy"),
            "typed",
            tag.as_deref(),
        )
        .await;
        assert!(
            !od_store::files::agent_hook::armed(&path),
            "{name}: the agent never wrote"
        );
        assert_eq!(res.status(), StatusCode::PRECONDITION_FAILED, "{name}");
        let kept = res.headers().get("x-od-kept-as").unwrap().to_str().unwrap();
        let kept = percent_decode(kept);
        assert_eq!(
            std::fs::read_to_string(dir.join(&kept)).unwrap(),
            "typed",
            "{name}"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), agent, "{name}");
    }
}
