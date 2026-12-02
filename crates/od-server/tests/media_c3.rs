//! Track C3 media routes through the real handlers: the catalogue lists
//! MiniMax speech and none of the retired providers, a Settings save keeps
//! a retired provider's stored key as it was, a MiniMax generation reaches
//! a loopback fake, and Tavily research is gone.

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use crate::common;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use od_content::ContentRoots;
use od_contracts::CreateProjectRequest;
use od_export::Renderer;
use od_server::AppState;
use od_server::routes::media::{Deps, routes_with};
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

struct NoRender;

impl Renderer for NoRender {
    common::unsupported!(render_slides, render_frames, print_pdf, capture_page);
}

struct Harness {
    _tmp: tempfile::TempDir,
    state: AppState,
    app: Router,
}

fn harness() -> Harness {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let content = tmp.path().join("no-content");
    let state = common::state(&data, ContentRoots::bundled(&content), &content);
    let deps = Deps {
        renderer: Arc::new(NoRender),
        // Never pick up a real key from the machine running the tests.
        env: Arc::new(|_: &str| None),
        limits: od_media::Limits {
            poll_interval: std::time::Duration::from_millis(10),
            ..od_media::Limits::default()
        },
    };
    let app = routes_with(deps).with_state(state.clone());
    Harness {
        _tmp: tmp,
        state,
        app,
    }
}

impl Harness {
    async fn send(&self, method: &str, path: &str, body: Option<Value>) -> (StatusCode, Value) {
        let mut req = Request::builder().method(method).uri(path);
        let body = match body {
            Some(v) => {
                req = req.header(header::CONTENT_TYPE, "application/json");
                Body::from(v.to_string())
            }
            None => Body::empty(),
        };
        let res = self
            .app
            .clone()
            .oneshot(req.body(body).unwrap())
            .await
            .unwrap();
        let status = res.status();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }
}

/// A MiniMax `t2a_v2` endpoint on 127.0.0.1: hex MP3 bytes for key `mm-1`.
async fn fake() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new().route(
        "/mm/t2a_v2",
        axum::routing::post(|h: axum::http::HeaderMap| async move {
            if h.get("authorization").unwrap() != "Bearer mm-1" {
                return (StatusCode::UNAUTHORIZED, "bad key").into_response();
            }
            axum::Json(json!({
                "data": {"audio": "fffb9044"},
                "extra_info": {"audio_length": 1200},
                "base_resp": {"status_code": 0}
            }))
            .into_response()
        }),
    );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    base
}

use axum::response::IntoResponse;

#[tokio::test]
async fn minimax_speech_is_listed_saved_and_called_and_retired_providers_are_not() {
    let h = harness();
    let (_, models) = h.send("GET", "/api/media/models", None).await;
    let ids: Vec<&str> = models["providers"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["id"].as_str())
        .collect();
    assert_eq!(ids, ["openai", "fal", "elevenlabs", "minimax"]);
    let model_ids: Vec<&str> = models["models"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|m| m["id"].as_str())
        .collect();
    for id in ["minimax-tts", "gpt-4o-mini-tts"] {
        assert!(model_ids.contains(&id), "{id} missing");
    }
    for id in ["grok-imagine-video", "leonardo-phoenix", "minimax-image-01"] {
        assert!(!model_ids.contains(&id), "{id} is retired");
    }

    // beta.83 saved a Tavily key: not shown, kept by a save of the others.
    let config = h.state.store.data_dir().root().join("media-config.json");
    std::fs::write(
        &config,
        r#"{"providers":{"tavily":{"apiKey":"tvly-9999"}}}"#,
    )
    .unwrap();
    let base = fake().await;
    let (status, saved) = h
        .send(
            "PUT",
            "/api/media/config",
            Some(json!({"providers": {
                "minimax": {"apiKey": "mm-1", "baseUrl": format!("{base}/mm")},
            }})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["providers"]["minimax"]["configured"], true);
    assert!(saved["providers"].get("tavily").is_none(), "{saved}");
    let stored: Value = serde_json::from_slice(&std::fs::read(&config).unwrap()).unwrap();
    assert_eq!(stored["providers"]["tavily"]["apiKey"], "tvly-9999");

    let (project, _) = h
        .state
        .store
        .create_project(CreateProjectRequest {
            name: "Media C3".to_owned(),
            ..CreateProjectRequest::default()
        })
        .unwrap();
    let (status, body) = h
        .send(
            "POST",
            &format!("/api/projects/{}/media/generate", project.id),
            Some(json!({"surface": "audio", "model": "minimax-tts", "prompt": "hello", "output": "hello"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        (body["name"].as_str(), body["provider"].as_str()),
        (Some("hello.mp3"), Some("minimax"))
    );
    // A model of a retired provider (an old project's metadata) is refused.
    let (status, body) = h
        .send(
            "POST",
            &format!("/api/projects/{}/media/generate", project.id),
            Some(json!({"surface": "image", "model": "grok-imagine-image", "prompt": "fox"})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    let (status, _) = h
        .send("POST", "/api/research/search", Some(json!({"query": "q"})))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
