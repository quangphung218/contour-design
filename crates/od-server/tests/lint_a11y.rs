//! `POST /api/projects/:id/lint/<path>` (#527): the source lint and the
//! accessibility check of the rendered page, what `od lint` gives the
//! agent. Fake renderers for each way the check ends; one run in real
//! Chrome (`OD_SKIP_CHROME_TESTS=1` skips it). The rules themselves are
//! tested in `od-render-cdp/tests/a11y.rs`.

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use crate::common;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, header};
use futures_util::future::BoxFuture;
use http_body_util::BodyExt;
use od_content::ContentRoots;
use od_contracts::CreateProjectRequest;
use od_export::{
    Capture, CaptureOptions, DeckMode, FrameOptions, FrameSet, RenderError, RenderResult,
    RenderTarget, Renderer, Slides,
};
use od_server::AppState;
use od_server::routes::preview_tools::{routes_with, routes_with_limit};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tower::ServiceExt;

/// What the fake's `evaluate_slides` does.
enum Check {
    /// Answers these pages, and keeps the page it was handed and the script.
    Pages(Vec<Value>),
    Unavailable,
    /// Never answers.
    Hangs,
}

struct Fake {
    check: Check,
    seen: Mutex<Vec<(String, String)>>,
}

impl Renderer for Fake {
    fn render_slides<'a>(
        &'a self,
        _: &'a RenderTarget,
        _: DeckMode,
    ) -> BoxFuture<'a, RenderResult<Slides>> {
        Box::pin(async { Err(RenderError::Unsupported("slides")) })
    }
    fn render_frames<'a>(
        &'a self,
        _: &'a RenderTarget,
        _: FrameOptions,
        _: &'a Path,
    ) -> BoxFuture<'a, RenderResult<FrameSet>> {
        Box::pin(async { Err(RenderError::Unsupported("frames")) })
    }
    fn print_pdf<'a>(
        &'a self,
        _: &'a RenderTarget,
        _: DeckMode,
    ) -> BoxFuture<'a, RenderResult<od_export::Printed>> {
        Box::pin(async { Err(RenderError::Unsupported("pdf")) })
    }
    fn capture_page<'a>(
        &'a self,
        _: &'a RenderTarget,
        _: CaptureOptions,
    ) -> BoxFuture<'a, RenderResult<Capture>> {
        Box::pin(async { Err(RenderError::Unsupported("capture")) })
    }
    fn evaluate_slides<'a>(
        &'a self,
        target: &'a RenderTarget,
        js: &'a str,
    ) -> BoxFuture<'a, RenderResult<Vec<Value>>> {
        Box::pin(async move {
            let html = std::fs::read_to_string(&target.html_path).unwrap();
            self.seen.lock().unwrap().push((html, js.to_owned()));
            match &self.check {
                Check::Pages(p) => Ok(p.clone()),
                Check::Unavailable => Err(RenderError::Unavailable("no Chrome found".into())),
                Check::Hangs => std::future::pending().await,
            }
        })
    }
}

struct Harness {
    _tmp: tempfile::TempDir,
    state: AppState,
    fake: Arc<Fake>,
    app: Router,
}

fn harness_with(renderer: Arc<dyn Renderer>, fake: Arc<Fake>) -> Harness {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let empty = tmp.path().join("content");
    let state = common::state(&data, ContentRoots::bundled(&empty), &empty);
    let app = routes_with(renderer).with_state(state.clone());
    Harness {
        _tmp: tmp,
        state,
        fake,
        app,
    }
}

fn harness(check: Check) -> Harness {
    let fake = Arc::new(Fake {
        check,
        seen: Mutex::default(),
    });
    harness_with(Arc::clone(&fake) as Arc<dyn Renderer>, fake)
}

fn harness_limited(check: Check, limit: Duration) -> Harness {
    let mut h = harness(check);
    h.app = routes_with_limit(Arc::clone(&h.fake) as Arc<dyn Renderer>, limit)
        .with_state(h.state.clone());
    h
}

impl Harness {
    fn project_with(&self, name: &str, html: &str) -> String {
        let (p, _) = self
            .state
            .store
            .create_project(CreateProjectRequest {
                name: "A11y".to_owned(),
                ..CreateProjectRequest::default()
            })
            .unwrap();
        self.state
            .store
            .write_file(&p.id, name, html.as_bytes(), true, None)
            .unwrap();
        self.state
            .store
            .write_file(
                &p.id,
                &name.replace("index.html", "site.css"),
                b"p{color:#999}",
                true,
                None,
            )
            .unwrap();
        p.id
    }

    async fn lint(&self, method: &str, uri: &str) -> (u16, Value) {
        let req = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::empty())
            .unwrap();
        let res = self.app.clone().oneshot(req).await.unwrap();
        let status = res.status().as_u16();
        let body = res.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }
}

/// An emoji icon (anti-slop) and a page the check finds fault with.
const PAGE: &str = r#"<!doctype html><html><head><link rel="stylesheet" href="site.css"></head>
<body><h3>🚀 Fast</h3><p>Grey</p></body></html>"#;

fn finding(id: &str, selector: &str) -> Value {
    json!({"severity": "P1", "id": id, "message": format!("{id} message"), "fix": "fix it", "selector": selector})
}

#[tokio::test]
async fn a_post_adds_the_rendered_pages_accessibility_findings_and_a_get_does_not() {
    let pages = vec![
        json!({"findings": [finding("color-contrast", "p:nth-of-type(1)"), finding("html-has-lang", "html")]}),
        json!({"findings": [finding("html-has-lang", "html"), finding("image-alt", "img:nth-of-type(1)")]}),
    ];
    let h = harness(Check::Pages(pages));
    let id = h.project_with("pages/index.html", PAGE);
    let uri = format!("/api/projects/{id}/lint/pages/index.html");

    let (status, got) = h.lint("GET", &uri).await;
    assert_eq!(status, 200);
    assert!(
        h.fake.seen.lock().unwrap().is_empty(),
        "a GET starts no Chrome"
    );
    assert!(
        !got["agentMessage"]
            .as_str()
            .unwrap()
            .contains("<a11y-check>"),
        "{got}"
    );

    let (status, got) = h.lint("POST", &uri).await;
    assert_eq!(status, 200, "{got}");
    let ids: Vec<(&str, Value)> = got["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (f["id"].as_str().unwrap(), f["slide"].clone()))
        .collect();
    // The source lint first, then the check's, each element once, slide by slide.
    assert_eq!(ids[0].0, "emoji-icon", "{got}");
    assert_eq!(
        ids[ids.len() - 3..],
        [
            ("color-contrast", json!(1)),
            ("html-has-lang", json!(1)),
            ("image-alt", json!(2))
        ],
        "{got}"
    );
    let message = got["agentMessage"].as_str().unwrap();
    let lint_at = message.find("<artifact-lint>").unwrap();
    let a11y_at = message.find("<a11y-check>").unwrap();
    assert!(lint_at < a11y_at, "{message}");
    assert!(
        message.contains("**[P1] image-alt** (slide 2)"),
        "{message}"
    );
    assert!(got.get("a11yError").is_none(), "{got}");

    // The page the renderer got is the bundled one (its stylesheet inlined:
    // `p{color:#999}` as a data URL),
    // and the script is the check's.
    let seen = h.fake.seen.lock().unwrap();
    let (html, js) = &seen[0];
    assert!(
        html.contains("data:text/css;charset=utf-8;base64,cHtjb2xvcjojOTk5fQ=="),
        "{html}"
    );
    assert!(js.contains("odA11yCheck"), "{js}");
}

#[tokio::test]
async fn without_chrome_the_lint_answers_and_says_the_check_did_not_run() {
    let h = harness(Check::Unavailable);
    let id = h.project_with("index.html", PAGE);
    let (status, got) = h
        .lint("POST", &format!("/api/projects/{id}/lint/index.html"))
        .await;
    assert_eq!(status, 200, "{got}");
    assert_eq!(got["findings"][0]["id"], "emoji-icon");
    assert!(
        got["a11yError"]
            .as_str()
            .unwrap()
            .contains("no Chrome found"),
        "{got}"
    );
    let message = got["agentMessage"].as_str().unwrap();
    assert!(message.contains("<artifact-lint>"), "{message}");
    assert!(message.contains("did not run: "), "{message}");

    // The renderer the daemon has, with no browser to find: the same.
    let real = od_render_cdp::CdpRenderer::with_executable("/no/chrome/here");
    let fake = Arc::new(Fake {
        check: Check::Unavailable,
        seen: Mutex::default(),
    });
    let h = harness_with(Arc::new(real), fake);
    let id = h.project_with("index.html", PAGE);
    let (status, got) = h
        .lint("POST", &format!("/api/projects/{id}/lint/index.html"))
        .await;
    assert_eq!(status, 200, "{got}");
    assert!(got["a11yError"].is_string(), "{got}");

    // Not an HTML file, or none: refused as by GET.
    let (status, _) = h
        .lint("POST", &format!("/api/projects/{id}/lint/site.css"))
        .await;
    assert_eq!(status, 415);
    let (status, _) = h
        .lint("POST", &format!("/api/projects/{id}/lint/nope.html"))
        .await;
    assert_eq!(status, 404);
}

#[tokio::test]
async fn a_check_that_never_ends_gives_up_at_its_limit() {
    let h = harness_limited(Check::Hangs, Duration::from_millis(500));
    let id = h.project_with("index.html", PAGE);
    let started = Instant::now();
    let (status, got) = h
        .lint("POST", &format!("/api/projects/{id}/lint/index.html"))
        .await;
    assert_eq!(status, 200, "{got}");
    assert!(started.elapsed() >= Duration::from_millis(500));
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "{:?}",
        started.elapsed()
    );
    assert!(
        got["a11yError"].as_str().unwrap().contains("within 0.5 s"),
        "{got}"
    );
    assert_eq!(got["findings"][0]["id"], "emoji-icon");
    assert_eq!(h.fake.seen.lock().unwrap().len(), 1, "the check did start");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_chrome_gives_the_agent_the_pages_findings() {
    if std::env::var("OD_SKIP_CHROME_TESTS").as_deref() == Ok("1") {
        return;
    }
    let exe = od_render_cdp::find_chrome().expect("Chrome is required");
    let mut renderer = od_render_cdp::CdpRenderer::with_executable(exe);
    if !od_render_cdp::chrome_sandbox_works(&od_render_cdp::find_chrome().unwrap()) {
        renderer = renderer.without_chrome_sandbox();
    }
    let fake = Arc::new(Fake {
        check: Check::Unavailable,
        seen: Mutex::default(),
    });
    let h = harness_with(Arc::new(renderer.clone()), fake);
    let id = h.project_with("index.html", PAGE);
    let started = Instant::now();
    let (status, got) = h
        .lint("POST", &format!("/api/projects/{id}/lint/index.html"))
        .await;
    assert_eq!(status, 200, "{got}");
    assert!(got.get("a11yError").is_none(), "{got}");
    let contrast: Vec<&Value> = got["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["id"] == "color-contrast")
        .collect();
    // The grey comes from the linked stylesheet: bundled before the render.
    assert_eq!(contrast.len(), 1, "{got}");
    assert_eq!(contrast[0]["measure"], "2.85:1, needs 4.5:1");
    assert!(
        got["agentMessage"]
            .as_str()
            .unwrap()
            .contains("html-has-lang"),
        "{got}"
    );
    assert!(started.elapsed() < Duration::from_secs(60));
    renderer.close_browsers().await;
}
