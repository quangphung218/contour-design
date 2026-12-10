//! "Find in project" over HTTP (#529): `GET /api/projects/{id}/search`.

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use axum::Router;
use axum::http::StatusCode;
use od_server::router;
use serde_json::{Value, json};
use std::path::PathBuf;

use crate::common;

use common::{call, json_of, state_in as state};

async fn project(app: &Router, files: &[(&str, &str)]) -> String {
    let (s, b) = call(app, "POST", "/api/projects", Some(json!({"name": "Bank"}))).await;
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

async fn search(app: &Router, id: &str, query: &str) -> (StatusCode, Value) {
    let (s, b) = call(
        app,
        "GET",
        &format!("/api/projects/{id}/search?{query}"),
        None,
    )
    .await;
    (s, serde_json::from_slice(&b).unwrap_or(Value::Null))
}

fn places(v: &Value) -> Vec<(String, u64, u64)> {
    v["hits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| {
            (
                h["path"].as_str().unwrap().to_owned(),
                h["line"].as_u64().unwrap(),
                h["col"].as_u64().unwrap(),
            )
        })
        .collect()
}

fn dir_of(tmp: &std::path::Path, id: &str) -> PathBuf {
    tmp.join(format!("data/projects/{id}"))
}

#[tokio::test]
async fn a_search_folds_as_the_global_search_and_says_where() {
    let tmp = tempfile::tempdir().unwrap();
    let app = router(state(tmp.path()));
    let id = project(
        &app,
        &[
            ("index.html", "<!doctype html><html><body>\n<h1>Ngân hàng ABC</h1>\n  <p>Lorem ipsum</p>\n</body></html>"),
            ("pages/about.html", "<body><p data-od-id=\"intro\">Ngan hang so 1</p></body>"),
            ("styles.css", "/* NGÂN HÀNG */\nbody{}"),
            ("notes.md", "Nothing here"),
        ],
    )
    .await;
    let (s, v) = search(&app, &id, "q=ngan%20hang").await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(
        places(&v),
        [
            ("index.html".to_owned(), 2, 5),
            ("pages/about.html".to_owned(), 1, 29),
            ("styles.css".to_owned(), 1, 4),
        ]
    );
    let first = &v["hits"][0];
    assert_eq!(first["len"], 9);
    assert_eq!(first["preview"], "<h1>Ngân hàng ABC</h1>");
    assert_eq!(first["previewStart"], 4);
    assert_eq!(
        first["selector"],
        "html > body:nth-of-type(1) > h1:nth-of-type(1)"
    );
    assert_eq!(v["hits"][1]["selector"], "[data-od-id=\"intro\"]");
    assert!(v["hits"][2].get("selector").is_none(), "a stylesheet");
    assert_eq!(v["truncated"], false);
    assert_eq!(v["files"], 4);

    // Match case: as written only.
    let (_, v) = search(&app, &id, "q=Ngan&case=1").await;
    assert_eq!(places(&v), [("pages/about.html".to_owned(), 1, 29)]);
    // A path glob.
    let (_, v) = search(&app, &id, "q=ngan&glob=*.css").await;
    assert_eq!(places(&v), [("styles.css".to_owned(), 1, 4)]);
    // A regex, and the limit.
    let (_, v) = search(&app, &id, "q=l.rem&regex=1").await;
    assert_eq!(places(&v), [("index.html".to_owned(), 3, 6)]);
    let (_, v) = search(&app, &id, "q=ngan&limit=2").await;
    assert_eq!(v["hits"].as_array().unwrap().len(), 2);
    assert_eq!(v["truncated"], true);
    // Nothing asked, nothing walked.
    let (s, v) = search(&app, &id, "q=").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v, json!({"hits": [], "truncated": false, "files": 0}));
}

/// #569: files in natural order, as the Files tree lists them, and that
/// order decides which hits stay under `limit`: pages 1 and 2, not 1 and 10.
#[tokio::test]
async fn hits_come_in_natural_file_order_and_the_limit_keeps_the_first() {
    let tmp = tempfile::tempdir().unwrap();
    let app = router(state(tmp.path()));
    let names: Vec<String> = [11, 3, 10, 1, 2]
        .iter()
        .map(|n| format!("trang-con-so-{n}-dai.html"))
        .collect();
    let files: Vec<(&str, &str)> = names.iter().map(|n| (n.as_str(), "<p>Lorem</p>")).collect();
    let id = project(&app, &files).await;
    let paths = |v: &Value| -> Vec<String> { places(v).into_iter().map(|p| p.0).collect() };
    let want = |ns: &[u8]| -> Vec<String> {
        ns.iter()
            .map(|n| format!("trang-con-so-{n}-dai.html"))
            .collect()
    };
    let (_, v) = search(&app, &id, "q=lorem").await;
    assert_eq!(paths(&v), want(&[1, 2, 3, 10, 11]));
    let (_, v) = search(&app, &id, "q=lorem&limit=2").await;
    assert_eq!(paths(&v), want(&[1, 2]));
    assert_eq!(v["truncated"], true);
}

#[tokio::test]
async fn an_invalid_regex_is_refused_with_its_own_code() {
    let tmp = tempfile::tempdir().unwrap();
    let app = router(state(tmp.path()));
    let id = project(&app, &[("a.html", "x")]).await;
    let (s, v) = search(&app, &id, "q=(unclosed&regex=1").await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert_eq!(v["error"]["code"], "INVALID_SEARCH_PATTERN");
    assert!(v["error"].get("params").is_none(), "{v}");
    let (s, _) = search(&app, "nope", "q=x").await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

/// Links (to a file or a folder outside), a FIFO, a file past the cap, an
/// unreadable one, binaries and generated folders are skipped: the search
/// answers, at once, with the rest; nothing from outside.
#[tokio::test]
async fn what_a_search_cannot_read_is_skipped_without_waiting() {
    let tmp = tempfile::tempdir().unwrap();
    let app = router(state(tmp.path()));
    let id = project(&app, &[("index.html", "<p>lorem</p>")]).await;
    let dir = dir_of(tmp.path(), &id);
    let outside = tmp.path().join("outside");
    std::fs::create_dir_all(outside.join("d")).unwrap();
    std::fs::write(outside.join("secret.html"), "lorem outside").unwrap();
    std::fs::write(outside.join("d/x.html"), "lorem outside").unwrap();
    std::fs::create_dir_all(dir.join("node_modules/pkg")).unwrap();
    std::fs::write(dir.join("node_modules/pkg/a.js"), "lorem").unwrap();
    std::fs::write(dir.join("logo.png"), "lorem").unwrap();
    std::fs::write(dir.join("blob.txt"), b"lorem\0").unwrap();
    let big = format!(
        "lorem{}",
        " ".repeat(usize::try_from(od_store::search::MAX_SEARCH_FILE_BYTES).unwrap())
    );
    std::fs::write(dir.join("big.txt"), big).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::os::unix::fs::symlink(outside.join("secret.html"), dir.join("link.html")).unwrap();
        std::os::unix::fs::symlink(outside.join("d"), dir.join("linked")).unwrap();
        nix::unistd::mkfifo(&dir.join("pipe.html"), nix::sys::stat::Mode::S_IRWXU).unwrap();
        std::fs::write(dir.join("locked.html"), "lorem").unwrap();
        std::fs::set_permissions(
            dir.join("locked.html"),
            std::fs::Permissions::from_mode(0o000),
        )
        .unwrap();
    }
    let answer = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        search(&app, &id, "q=lorem"),
    );
    let (s, v) = answer.await.expect("a FIFO never holds the search");
    assert_eq!(s, StatusCode::OK, "{v}");
    let mut found: Vec<String> = places(&v).into_iter().map(|(p, _, _)| p).collect();
    // Root reads a 0000 file all the same.
    if std::fs::read(dir.join("locked.html")).is_ok() {
        found.retain(|p| p != "locked.html");
    }
    assert_eq!(found, ["index.html"]);
    assert!(!v.to_string().contains("outside"));
}

/// A draft image no comment took is no part of the project (od-server
/// invariant 6): an SVG is text, and is not searched.
#[tokio::test]
async fn a_draft_image_is_not_searched() {
    let tmp = tempfile::tempdir().unwrap();
    let st = state(tmp.path());
    let app = router(st.clone());
    let id = project(&app, &[("index.html", "<p>lorem</p>")]).await;
    st.store
        .upload_files(
            &id,
            Some("comments"),
            &[("draft.svg", b"<svg><text>lorem</text></svg>".as_slice())],
            Some("session-1"),
        )
        .unwrap();
    st.store
        .upload_files(
            &id,
            Some("comments"),
            &[("kept.svg", b"<svg><text>lorem</text></svg>".as_slice())],
            None,
        )
        .unwrap();
    let (_, v) = search(&app, &id, "q=lorem").await;
    let found: Vec<String> = places(&v).into_iter().map(|(p, _, _)| p).collect();
    assert_eq!(found, ["comments/kept.svg", "index.html"]);
}

/// Acceptance (#529): 5,000 files, 50 MB, a search that reads them all
/// (the word is in none), in 150 ms or less on a release build, warm.
/// `cargo test --release -p od-server --test it search::a_large -- --ignored --nocapture`
#[tokio::test]
#[ignore = "timing: run on a release build"]
async fn a_large_project_is_searched_within_its_budget() {
    let tmp = tempfile::tempdir().unwrap();
    let app = router(state(tmp.path()));
    let id = project(&app, &[]).await;
    let dir = dir_of(tmp.path(), &id);
    let line =
        "<p class=\"text-sm\">Thiết kế trang chủ ngân hàng, lorem ipsum dolor sit amet.</p>\n";
    let page = line.repeat(10_000 / line.len() + 1);
    for n in 0..5_000 {
        let sub = dir.join(format!("pages/{:02}", n % 50));
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join(format!("p{n}.html")), &page).unwrap();
    }
    let total: usize = page.len() * 5_000;
    assert!(total >= 50_000_000, "{total}");
    // Warm the cache.
    let (_, v) = search(&app, &id, "q=zzqx").await;
    assert_eq!(v["files"], 5_000);
    for (label, query) in [
        ("plain, no match", "q=zzqx"),
        ("folded Vietnamese, no match", "q=ng%C3%A2n%20qu%E1%BB%B9"),
        ("regex, no match", "q=zz%5Cd%2Bqx&regex=1"),
        ("plain, many matches", "q=lorem"),
    ] {
        let mut best = std::time::Duration::MAX;
        for _ in 0..5 {
            let start = std::time::Instant::now();
            let (s, _) = search(&app, &id, query).await;
            assert_eq!(s, StatusCode::OK);
            best = best.min(start.elapsed());
        }
        println!("search {label}: {} ms (best of 5)", best.as_millis());
        assert!(
            best <= std::time::Duration::from_millis(150),
            "{label}: {best:?}"
        );
    }
}
