//! UI routes: app-config, folder import, static bundle.

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use od_server::router;
use od_server::routes::ui::routes_with_dist;
use serde_json::json;
use std::path::Path;
use tower::ServiceExt;

use crate::common;

use common::{call, json_of, state_in as state};

#[tokio::test]
async fn app_config_round_trip() {
    let tmp = tempfile::tempdir().unwrap();
    let app = router(state(tmp.path()));

    let (s, b) = call(&app, "GET", "/api/app-config", None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(json_of(&b), json!({}));

    let patch = json!({"agentId": "claude", "model": "opus", "agentPermissionMode": "ask"});
    let (s, b) = call(&app, "PUT", "/api/app-config", Some(patch.clone())).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(json_of(&b), patch);

    let (s, _) = call(
        &app,
        "PUT",
        "/api/app-config",
        Some(json!({"agentPermissionMode": "never"})),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    let (_, b) = call(&app, "PUT", "/api/app-config", Some(json!({"model": null}))).await;
    assert_eq!(
        json_of(&b),
        json!({"agentId": "claude", "agentPermissionMode": "ask"})
    );
    // Persisted on disk, readable by the run engine.
    let on_disk = std::fs::read(tmp.path().join("data/app-config.json")).unwrap();
    assert_eq!(json_of(&on_disk)["agentPermissionMode"], "ask");
}

/// Puts something unreadable at `app-config.json`.
type MakeConfig = Box<dyn Fn(&Path)>;

/// `app-config.json` there but unreadable (not a JSON object, a link, a
/// FIFO, too large) holds settings that may matter (a BYOK key, the project
/// locations): no write replaces it, and `GET` says so rather than
/// answering the defaults of a first run.
#[tokio::test]
async fn an_unreadable_app_config_is_never_written_over() {
    // A JSON object past the 4 MB read: valid, yet not read whole.
    let too_large = format!(
        "{{\"theme\": \"dark\", \"pad\": \"{}\"}}",
        "x".repeat(5 * 1024 * 1024)
    );
    let cases: Vec<(&str, MakeConfig)> = vec![
        (
            "not json",
            Box::new(|p: &Path| std::fs::write(p, b"{\"byok\": {\"apiKey\": \"sk-1").unwrap()),
        ),
        (
            "an array",
            Box::new(|p: &Path| std::fs::write(p, b"[1]").unwrap()),
        ),
        (
            "too large",
            Box::new(move |p: &Path| std::fs::write(p, &too_large).unwrap()),
        ),
        #[cfg(unix)]
        (
            "a link",
            Box::new(|p: &Path| {
                let target = p.with_file_name("elsewhere.json");
                std::fs::write(&target, b"{\"theme\": \"dark\"}").unwrap();
                std::os::unix::fs::symlink(&target, p).unwrap();
            }),
        ),
        #[cfg(unix)]
        (
            "a fifo",
            Box::new(|p: &Path| {
                nix::unistd::mkfifo(p, nix::sys::stat::Mode::from_bits_truncate(0o600)).unwrap();
            }),
        ),
    ];
    for (what, make) in cases {
        let tmp = tempfile::tempdir().unwrap();
        let app = router(state(tmp.path()));
        let path = tmp.path().join("data/app-config.json");
        make(&path);
        let before = std::fs::symlink_metadata(&path).unwrap();
        let bytes = || std::fs::read(&path).ok();
        let held = if before.file_type().is_file() {
            bytes()
        } else {
            None
        };

        let (s, b) = call(&app, "GET", "/api/app-config", None).await;
        assert_eq!(s, StatusCode::OK, "{what}");
        assert_eq!(json_of(&b), json!({"configUnreadable": true}), "{what}");
        let writes = [
            ("PUT", "/api/app-config", json!({"theme": "light"})),
            (
                "POST",
                "/api/app-config/recent-dirs",
                json!({"path": "/tmp/x"}),
            ),
        ];
        for (method, uri, body) in writes {
            let (s, b) = call(&app, method, uri, Some(body)).await;
            assert_eq!(
                s,
                StatusCode::CONFLICT,
                "{what} {method} {uri}: {}",
                String::from_utf8_lossy(&b)
            );
        }
        let after = std::fs::symlink_metadata(&path).unwrap();
        assert_eq!(after.file_type(), before.file_type(), "{what}: replaced");
        if before.file_type().is_file() {
            assert_eq!(bytes(), held, "{what}: written over");
        }
    }
}

/// The flag `GET` answers for an unreadable config is never stored, even
/// sent back in a patch.
#[tokio::test]
async fn the_unreadable_flag_is_never_stored() {
    let tmp = tempfile::tempdir().unwrap();
    let app = router(state(tmp.path()));
    let (s, b) = call(
        &app,
        "PUT",
        "/api/app-config",
        Some(json!({"theme": "dark", "configUnreadable": true})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(json_of(&b), json!({"theme": "dark"}));
}

/// `media-config.json` there but unreadable (#437): `PUT
/// /api/media/config` answers 409 and keeps its bytes (the stored API
/// keys), and `GET /api/app-config` says so beside the settings, readable
/// or not, so every page can (#476). Each cell of app ok/broken × media
/// ok/broken: the flags answered are those of the files broken, and no
/// write stores either flag.
#[tokio::test]
async fn an_unreadable_media_config_is_never_written_over_and_said_everywhere() {
    let broken_app: &[u8] = br#"{"theme": "dark",}"#;
    let broken_media: &[u8] = br#"{"providers": {"openai": {"apiKey": "sk-1111"},}}"#;
    for app_ok in [true, false] {
        for media_ok in [true, false] {
            let cell = format!("app ok {app_ok}, media ok {media_ok}");
            let tmp = tempfile::tempdir().unwrap();
            let app = router(state(tmp.path()));
            let data = tmp.path().join("data");
            let app_path = data.join("app-config.json");
            let media_path = data.join("media-config.json");
            std::fs::write(
                &app_path,
                if app_ok {
                    &br#"{"theme": "dark"}"#[..]
                } else {
                    broken_app
                },
            )
            .unwrap();
            if !media_ok {
                std::fs::write(&media_path, broken_media).unwrap();
            }

            let (s, b) = call(&app, "GET", "/api/app-config", None).await;
            assert_eq!(s, StatusCode::OK, "{cell}");
            let mut expected = if app_ok {
                json!({"theme": "dark"})
            } else {
                json!({"configUnreadable": true})
            };
            if !media_ok {
                expected["mediaConfigUnreadable"] = json!(true);
            }
            assert_eq!(json_of(&b), expected, "{cell}");

            // A save sends both flags back: neither is stored.
            let patch =
                json!({"theme": "light", "configUnreadable": true, "mediaConfigUnreadable": true});
            let (s, b) = call(&app, "PUT", "/api/app-config", Some(patch)).await;
            if app_ok {
                assert_eq!(s, StatusCode::OK, "{cell}");
                let mut expected = json!({"theme": "light"});
                if !media_ok {
                    expected["mediaConfigUnreadable"] = json!(true);
                }
                assert_eq!(json_of(&b), expected, "{cell}: answer");
                let stored = std::fs::read(&app_path).unwrap();
                assert_eq!(
                    json_of(&stored),
                    json!({"theme": "light"}),
                    "{cell}: stored"
                );
                // A recent folder added answers the config, flag included.
                let (s, b) = call(
                    &app,
                    "POST",
                    "/api/app-config/recent-dirs",
                    Some(json!({"path": "/work/site"})),
                )
                .await;
                assert_eq!(s, StatusCode::OK, "{cell}");
                let mut expected = json!({"theme": "light", "recentLinkedDirs": ["/work/site"]});
                if !media_ok {
                    expected["mediaConfigUnreadable"] = json!(true);
                }
                assert_eq!(json_of(&b), expected, "{cell}: recent dirs");
            } else {
                assert_eq!(s, StatusCode::CONFLICT, "{cell}");
                assert_eq!(std::fs::read(&app_path).unwrap(), broken_app, "{cell}");
            }

            let save = json!({"providers": {
                "openai": {"apiKey": "", "preserveApiKey": true},
                "tavily": {"apiKey": "tvly-new"}
            }});
            let (s, b) = call(&app, "PUT", "/api/media/config", Some(save)).await;
            if media_ok {
                assert_eq!(s, StatusCode::OK, "{cell}");
            } else {
                assert_eq!(
                    s,
                    StatusCode::CONFLICT,
                    "{cell}: {}",
                    String::from_utf8_lossy(&b)
                );
                assert_eq!(
                    std::fs::read(&media_path).unwrap(),
                    broken_media,
                    "{cell}: keys lost"
                );
                let (_, b) = call(&app, "GET", "/api/media/config", None).await;
                assert_eq!(json_of(&b)["configUnreadable"], true, "{cell}");
            }
        }
    }
}

#[tokio::test]
async fn import_folder_points_at_folder() {
    // `tempdir()` names start with `.tmp`, a hidden segment import refuses.
    let tmp = tempfile::Builder::new().prefix("od-ui-").tempdir().unwrap();
    let app = router(state(tmp.path()));
    let folder = tmp.path().join("my-site");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("index.html"), "<h1>hi</h1>").unwrap();

    let (s, b) = call(
        &app,
        "POST",
        "/api/import/folder",
        Some(json!({"baseDir": folder})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{}", String::from_utf8_lossy(&b));
    let v = json_of(&b);
    assert_eq!(v["project"]["name"], "my-site");
    let id = v["project"]["id"].as_str().unwrap().to_owned();

    let (s, b) = call(
        &app,
        "GET",
        &format!("/api/projects/{id}/raw/index.html"),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(b, b"<h1>hi</h1>");

    let hidden = tmp.path().join(".fake-hidden");
    std::fs::create_dir_all(hidden.join("inside")).unwrap();
    let linked_hidden = tmp.path().join("visible-link");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&hidden, &linked_hidden).unwrap();
    for bad in [
        json!({"baseDir": "relative/dir"}),
        json!({"baseDir": "."}),
        json!({"baseDir": tmp.path().join("missing")}),
        json!({"baseDir": tmp.path().join("data")}),
        json!({"baseDir": "/"}),
        json!({"baseDir": hidden}),
        json!({"baseDir": hidden.join("inside")}),
        json!({"baseDir": linked_hidden}),
        json!({"baseDir": od_runtime::login_path::home_dir().unwrap()}),
    ] {
        let (s, _) = call(&app, "POST", "/api/import/folder", Some(bad.clone())).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{bad}");
    }
}

/// QA-028: a folder Contour cannot write to is refused, and leaves no
/// project behind however often the user tries.
#[cfg(unix)]
#[tokio::test]
async fn read_only_folder_is_refused_without_a_project() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::Builder::new().prefix("od-ui-").tempdir().unwrap();
    let app = router(state(tmp.path()));
    let folder = tmp.path().join("ro-site");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("index.html"), "<h1>hi</h1>").unwrap();
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o555)).unwrap();

    for _ in 0..2 {
        let (s, b) = call(
            &app,
            "POST",
            "/api/import/folder",
            Some(json!({"baseDir": folder})),
        )
        .await;
        assert_ne!(s, StatusCode::OK, "{}", String::from_utf8_lossy(&b));
        // QA-029: a code of its own and plain words naming the folder.
        assert_eq!(s, StatusCode::FORBIDDEN, "{}", String::from_utf8_lossy(&b));
        let err = &json_of(&b)["error"];
        assert_eq!(err["code"], "NO_WRITE_PERMISSION");
        let message = err["message"].as_str().unwrap();
        assert!(!message.contains("os error"), "{message}");
        assert!(
            message.contains("ro-site") && message.contains("permission"),
            "{message}"
        );
    }
    let (_, b) = call(&app, "GET", "/api/projects", None).await;
    let projects = json_of(&b)["projects"].as_array().unwrap().len();
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(projects, 0, "a refused folder left {projects} project(s)");
}

#[tokio::test]
async fn static_bundle_and_spa_fallback() {
    let tmp = tempfile::tempdir().unwrap();
    let dist = tmp.path().join("dist");
    std::fs::create_dir(&dist).unwrap();
    std::fs::write(dist.join("index.html"), "<!doctype html>app").unwrap();
    std::fs::write(dist.join("od-ui-abc_bg.wasm"), b"\0asm").unwrap();
    let app = Router::new()
        .merge(routes_with_dist(dist))
        .with_state(state(tmp.path()));

    let res = app
        .clone()
        .oneshot(
            Request::get("/od-ui-abc_bg.wasm")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()[header::CONTENT_TYPE], "application/wasm");

    // Client-side routes get index.html.
    let (s, b) = call(&app, "GET", "/projects/abc", None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(b, b"<!doctype html>app");

    // Unknown API routes stay JSON 404s, not the SPA.
    let (s, b) = call(&app, "GET", "/api/nope", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert_eq!(json_of(&b)["error"]["code"], "NOT_FOUND");

    let (s, _) = call(&app, "GET", "/../secret", None).await;
    assert_eq!(s, StatusCode::OK, "traversal falls back to index.html");
}

#[tokio::test]
async fn missing_bundle_explains_how_to_build() {
    let tmp = tempfile::tempdir().unwrap();
    let app = Router::new()
        .merge(routes_with_dist(tmp.path().join("nope")))
        .with_state(state(tmp.path()));
    let (s, b) = call(&app, "GET", "/", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert!(String::from_utf8_lossy(&b).contains("trunk build"));
}

// Track C4-depth: language files keep their names across builds, so they
// must be revalidated, unlike the fingerprinted bundle.
#[tokio::test]
async fn language_files_are_revalidated() {
    let tmp = tempfile::tempdir().unwrap();
    let dist = tmp.path().join("dist");
    std::fs::create_dir_all(dist.join("locales")).unwrap();
    std::fs::write(dist.join("index.html"), "<!doctype html>app").unwrap();
    std::fs::write(dist.join("locales/de.txt"), "NavHome = Startseite\n").unwrap();
    std::fs::write(dist.join("od-ui-abc.js"), "x").unwrap();
    let app = Router::new()
        .merge(routes_with_dist(dist))
        .with_state(state(tmp.path()));
    let get = |uri: &'static str| {
        let app = app.clone();
        async move {
            app.oneshot(Request::get(uri).body(Body::empty()).unwrap())
                .await
                .unwrap()
        }
    };
    let res = get("/locales/de.txt").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        res.headers()[header::CONTENT_TYPE],
        "text/plain; charset=utf-8"
    );
    assert_eq!(res.headers()[header::CACHE_CONTROL], "no-cache");
    let res = get("/od-ui-abc.js").await;
    assert_eq!(
        res.headers()[header::CACHE_CONTROL],
        "public, max-age=31536000, immutable"
    );
}
