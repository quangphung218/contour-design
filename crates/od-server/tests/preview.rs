//! Preview routes through the real router: preview scope + CSP, bridge
//! injection on `raw`, and the project events stream (spec 4.1, 5.5).

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use crate::common;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode, header};
use http_body_util::BodyExt;
use od_content::ContentRoots;
use od_contracts::{CreateProjectResponse, SetupStep, UsageResponse};
use od_preview::{PREVIEW_CSP, PreviewUrlResponse};
use od_server::router;
use od_store::{DataDir, Store};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tower::ServiceExt;

/// The latency test runs alone (write lock); the rest share (read lock).
/// Next to the others, each building a content index, one write on the
/// macos-15 runner took 374 ms to reach the stream.
static TIMING: tokio::sync::RwLock<()> = tokio::sync::RwLock::const_new(());

const DECK: &str = "<!doctype html><html><head><meta charset=utf-8><script>window.author=1</script></head>\
<body><img src=\"img/a.png\"><script src=\"app.js\"></script></body></html>";

struct App {
    _tmp: tempfile::TempDir,
    data: PathBuf,
    /// One router for the whole test: scopes and watchers live in it.
    app: Router,
    /// The router's own preview state (its scopes).
    preview: od_server::Preview,
}

struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    body: Vec<u8>,
}

impl Reply {
    fn text(&self) -> String {
        String::from_utf8(self.body.clone()).unwrap()
    }
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(|v| v.to_str().unwrap())
    }
}

fn app() -> App {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let empty = std::env::temp_dir().join("od-empty-content-for-tests");
    let state = common::state(&data, ContentRoots::bundled(&empty), &empty);
    let preview = state.preview.clone();
    App {
        _tmp: tmp,
        data,
        app: router(state),
        preview,
    }
}

impl App {
    async fn send(&self, req: Request<Body>) -> Reply {
        let res = self.app.clone().oneshot(req).await.unwrap();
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

    async fn post_json(&self, uri: &str, body: &Value) -> Reply {
        self.send(
            Request::post(uri)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
    }

    async fn project(&self) -> String {
        let r = self
            .post_json("/api/projects", &json!({ "name": "p" }))
            .await;
        assert_eq!(r.status, StatusCode::OK);
        serde_json::from_slice::<CreateProjectResponse>(&r.body)
            .unwrap()
            .project
            .id
    }

    async fn write(&self, id: &str, name: &str, content: &str) {
        let r = self
            .post_json(
                &format!("/api/projects/{id}/files"),
                &json!({ "name": name, "content": content }),
            )
            .await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    }

    async fn preview_url(&self, id: &str, file: &str) -> PreviewUrlResponse {
        let r = self
            .get(&format!("/api/projects/{id}/preview-url?file={file}"))
            .await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.text());
        assert_eq!(r.header("cache-control"), Some("no-store"));
        serde_json::from_slice(&r.body).unwrap()
    }
}

#[tokio::test]
async fn preview_scope_serves_with_strict_csp() {
    let _timing = TIMING.read().await;
    let a = app();
    let id = a.project().await;
    a.write(&id, "deck/index.html", DECK).await;

    let p = a.preview_url(&id, "deck/index.html").await;
    assert_eq!(p.file, "deck/index.html");
    assert_eq!(p.csp, PREVIEW_CSP);
    assert_eq!(p.iframe_sandbox, "allow-scripts allow-forms");
    assert!(p.opaque_origin);
    assert!(p.url.starts_with(&format!("/api/projects/{id}/preview/")));
    assert!(p.url.ends_with("/deck/index.html"));

    let r = a.get(&p.url).await;
    assert_eq!(r.status, StatusCode::OK);
    let csp = r.header("content-security-policy").unwrap();
    assert_eq!(csp, PREVIEW_CSP);
    for directive in [
        "default-src 'self' data: blob:",
        "connect-src 'none'",
        "form-action 'none'",
        "base-uri 'none'",
    ] {
        assert!(csp.contains(directive), "{directive}");
    }
    assert_eq!(r.header("x-content-type-options"), Some("nosniff"));
    assert_eq!(r.header("cache-control"), Some("no-store"));
    assert_eq!(r.text(), DECK, "no bridge unless asked");

    let bridged = a.get(&format!("{}?bridge=1", p.url)).await;
    assert_eq!(bridged.header("x-od-bridge"), Some("injected"));
    assert_eq!(bridged.header("content-security-policy"), Some(PREVIEW_CSP));
    let html = bridged.text();
    let bridge = html.find("<script data-od-bridge>").unwrap();
    assert!(bridge < html.find("window.author").unwrap());
    assert!(
        !html.contains("data-od-preview-base"),
        "base-uri 'none' forbids it"
    );
    assert_eq!(
        bridged.header("content-length").unwrap(),
        html.len().to_string()
    );
}

#[tokio::test]
async fn preview_scope_is_checked() {
    let _timing = TIMING.read().await;
    let a = app();
    let id = a.project().await;
    let other = a.project().await;
    a.write(&id, "index.html", "<p>x</p>").await;
    a.write(&other, "index.html", "<p>y</p>").await;
    let p = a.preview_url(&id, "index.html").await;
    let token = p.url.split('/').nth(5).unwrap();

    let r = a
        .get(&format!("/api/projects/{other}/preview/{token}/index.html"))
        .await;
    assert_eq!(
        r.status,
        StatusCode::NOT_FOUND,
        "scope bound to its project"
    );
    let r = a
        .get(&format!(
            "/api/projects/{id}/preview/0123456789abcdef/index.html"
        ))
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = a
        .get(&format!("/api/projects/{id}/preview/bad!/index.html"))
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let r = a
        .get(&format!(
            "/api/projects/{id}/preview/{token}/../../etc/passwd"
        ))
        .await;
    assert!(r.status.is_client_error());
    let r = a
        .get(&format!("/api/projects/{id}/preview-url?file=nope.html"))
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);

    // Sandboxed iframes (Origin: null) may load scoped assets.
    let r = a
        .send(
            Request::get(&p.url)
                .header(header::ORIGIN, "null")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.header("access-control-allow-origin"), Some("*"));
    let r = a
        .send(
            Request::get(format!("/api/projects/{id}/preview-url?file=index.html"))
                .header(header::ORIGIN, "null")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "minting stays host-only");
}

#[tokio::test]
async fn raw_bridge_injects_before_author_scripts_with_scoped_base() {
    let _timing = TIMING.read().await;
    let a = app();
    let id = a.project().await;
    a.write(&id, "deck/index.html", DECK).await;
    a.write(&id, "deck/app.js", "window.app=1").await;

    let plain = a
        .get(&format!("/api/projects/{id}/raw/deck/index.html"))
        .await;
    assert_eq!(plain.text(), DECK);
    assert!(plain.header("etag").is_some());

    let uri = format!("/api/projects/{id}/raw/deck/index.html?v=1&bridge=1");
    let r = a
        .send(
            Request::get(&uri)
                .header(header::IF_NONE_MATCH, plain.header("etag").unwrap())
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(
        r.status,
        StatusCode::OK,
        "validators do not apply to injected bytes"
    );
    assert_eq!(r.header("x-od-bridge"), Some("injected"));
    assert_eq!(r.header("etag"), None);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let html = r.text();
    let base_at = html.find("<base href=\"").unwrap();
    let bridge_at = html.find("<script data-od-bridge>").unwrap();
    assert!(base_at < bridge_at && bridge_at < html.find("window.author").unwrap());

    let href = html[base_at + 12..].split('"').next().unwrap().to_owned();
    assert!(href.starts_with(&format!("/api/projects/{id}/preview/")));
    assert!(href.ends_with("/deck/"));
    let asset = a.get(&format!("{href}app.js")).await;
    assert_eq!(asset.status, StatusCode::OK, "base points at a live scope");
    assert_eq!(asset.text(), "window.app=1");

    let again = a.get(&uri).await;
    assert_eq!(
        again.text(),
        html,
        "same scope → stable bytes, no iframe reload"
    );

    let css = a
        .get(&format!("/api/projects/{id}/raw/deck/app.js?bridge=1"))
        .await;
    assert_eq!(css.text(), "window.app=1", "only HTML is rewritten");
}

/// The `href` of the daemon's `<base>` in `html`, if it put one.
/// The `<base>` into the scope `href` and the script that keeps a page's
/// `#…` links in the page, as a page whose scripts run gets them.
fn live_base(href: &str) -> String {
    format!(
        "<base href=\"{href}\" data-od-preview-base><script data-od-anchor>{}</script>",
        od_preview::ANCHOR_JS
    )
}

fn preview_base(html: &str) -> Option<String> {
    let at = html.find("<base href=\"")?;
    let tag_end = at + html[at..].find('>')?;
    html[at..tag_end]
        .contains("data-od-preview-base")
        .then(|| html[at + 12..].split('"').next().unwrap().to_owned())
}

/// A page over 2 MiB gets no bridge, but the `<base>` into the project's
/// scope alone, spliced into the file streamed as it is: its fonts and
/// module scripts load in the sandboxed frame as a bridged page's do. An
/// author's `<base href>` stays; a plain `raw` read is the file's bytes.
#[tokio::test]
async fn raw_bridge_skips_html_over_2_mib_but_gives_it_its_scope() {
    let _timing = TIMING.read().await;
    let a = app();
    let id = a.project().await;
    let big = format!(
        "<!doctype html><html><head><script type=module src=mod.js></script></head><body>{}</body></html>",
        "x".repeat(2 * 1024 * 1024)
    );
    let dir = a.data.join("projects").join(&id);
    std::fs::create_dir_all(dir.join("deck")).unwrap();
    std::fs::write(dir.join("deck/big.html"), &big).unwrap();
    a.write(&id, "deck/mod.js", "document.body.dataset.mod='ran'")
        .await;
    let r = a
        .get(&format!(
            "/api/projects/{id}/raw/deck/big.html?bridge=1&v=1"
        ))
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.header("x-od-bridge"), Some("skipped"));
    assert_eq!(r.header("etag"), None);
    assert_eq!(r.header("accept-ranges"), None);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    assert_eq!(
        r.header("content-security-policy"),
        Some(od_preview::RAW_CSP)
    );
    // A length from the file's size would cut the answer short if an
    // agent wrote the file meanwhile.
    assert_eq!(r.header("content-length"), None);
    let html = r.text();
    assert!(!html.contains("data-od-bridge"), "no bridge");
    let href = preview_base(&html).expect("a base into the scope");
    assert!(href.starts_with(&format!("/api/projects/{id}/preview/")));
    assert!(href.ends_with("/deck/"), "{href}");
    let tag = live_base(&href);
    assert_eq!(
        html,
        format!("<!doctype html>{tag}{}", &big["<!doctype html>".len()..]),
        "the file as it is, the base after its doctype"
    );
    let module = null_origin(&a, &format!("{href}mod.js")).await;
    assert_eq!(module.status, StatusCode::OK);
    assert_eq!(module.header("access-control-allow-origin"), Some("*"));

    // Read without the bridge (an export, an editor): the file's bytes.
    let plain = a
        .get(&format!("/api/projects/{id}/raw/deck/big.html"))
        .await;
    assert_eq!(plain.body, big.as_bytes());
    assert!(plain.header("etag").is_some());

    // The author's own `<base href>`, past the first 64 KiB: it stays.
    let own = format!("{big}<base href=\"assets/\">");
    std::fs::write(dir.join("own.html"), &own).unwrap();
    let r = a
        .get(&format!("/api/projects/{id}/raw/own.html?bridge=1"))
        .await;
    assert_eq!(r.body, own.as_bytes());
}

/// A page the bridge cannot go in (one lol_html cannot parse) gets the
/// `<base>` into the scope alone, as one too large for it does.
#[tokio::test]
async fn a_page_the_bridge_cannot_go_in_still_gets_its_scope() {
    let _timing = TIMING.read().await;
    let a = app();
    let id = a.project().await;
    let page = "<!doctype html><select><xmp><script>\"use strict\";</script></select>\
                <script type=module src=mod.js></script>";
    a.write(&id, "odd.html", page).await;
    a.write(&id, "mod.js", "document.body.dataset.mod='ran'")
        .await;
    let r = a
        .get(&format!("/api/projects/{id}/raw/odd.html?bridge=1"))
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.header("x-od-bridge"), Some("skipped"));
    assert_eq!(r.header("etag"), None);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    assert_eq!(
        r.header("content-length"),
        Some(r.body.len().to_string().as_str())
    );
    let html = r.text();
    assert!(!html.contains("data-od-bridge"), "no bridge");
    let href = preview_base(&html).expect("a base into the scope");
    let tag = live_base(&href);
    assert_eq!(
        html,
        format!("<!doctype html>{tag}{}", &page["<!doctype html>".len()..])
    );
    let module = null_origin(&a, &format!("{href}mod.js")).await;
    assert_eq!(module.header("access-control-allow-origin"), Some("*"));
}

/// A GET keeps nothing (od-server trap, #271): an `<img>` on any site may
/// send one. A bridged `raw` load takes the project's live scope only when
/// the bridge goes into its page.
#[tokio::test]
async fn a_bridged_load_that_serves_no_page_keeps_no_scope() {
    let _timing = TIMING.read().await;
    let a = app();
    for i in 0..100 {
        let id = match i % 4 {
            0 => format!("nope-{i}"),
            1 => format!("%2E%2E{i}"),
            2 => format!("a%20b{i}"),
            _ => "x".repeat(129 + i),
        };
        let query = if i % 2 == 0 {
            format!("bridge=1&key={i:08}")
        } else {
            "still=1".to_owned()
        };
        let r = a
            .get(&format!("/api/projects/{id}/raw/index.html?{query}"))
            .await;
        assert!(r.status.is_client_error(), "{id}: {}", r.status);
    }
    assert_eq!(
        a.preview.scopes.live_count(),
        0,
        "unknown ids keep no scope"
    );

    let id = a.project().await;
    a.write(&id, "app.js", "window.app=1").await;
    let big = format!("<html><body>{}</body></html>", "x".repeat(2 * 1024 * 1024));
    std::fs::write(a.data.join("projects").join(&id).join("big.html"), &big).unwrap();
    // A blank cover (a page over 5 MiB) loads nothing from the project.
    let huge = "x".repeat(usize::try_from(od_preview::still::MAX_STILL_BYTES).unwrap() + 1);
    std::fs::write(a.data.join("projects").join(&id).join("huge.html"), huge).unwrap();
    for (query, file, status) in [
        ("bridge=1", "missing.html", StatusCode::NOT_FOUND),
        ("still=1", "missing.html", StatusCode::NOT_FOUND),
        ("bridge=1&still=1", "missing.html", StatusCode::NOT_FOUND),
        ("bridge=1", "app.js", StatusCode::OK),
        ("still=1", "app.js", StatusCode::OK),
        ("v=1", "big.html", StatusCode::OK),
        ("still=1", "huge.html", StatusCode::OK),
    ] {
        let r = a
            .get(&format!("/api/projects/{id}/raw/{file}?{query}"))
            .await;
        assert_eq!(r.status, status, "{file}?{query}");
        assert_eq!(
            a.preview.scopes.live_count(),
            0,
            "{file}?{query} keeps no scope"
        );
    }

    a.write(&id, "index.html", DECK).await;
    a.write(&id, "deck/index.html", DECK).await;
    for _ in 0..50 {
        let r = a
            .get(&format!("/api/projects/{id}/raw/index.html?still=1"))
            .await;
        assert!(preview_base(&r.text()).is_some());
    }
    for (file, query, bridge) in [
        ("index.html", "bridge=1", Some("injected")),
        ("index.html", "bridge=1", Some("injected")),
        ("deck/index.html", "bridge=1", Some("injected")),
        ("big.html", "bridge=1", Some("skipped")),
        ("index.html", "still=1", None),
        ("deck/index.html", "bridge=1&still=1", Some("skipped")),
    ] {
        let r = a
            .get(&format!("/api/projects/{id}/raw/{file}?{query}"))
            .await;
        assert_eq!(r.header("x-od-bridge"), bridge, "{file}?{query}");
        assert!(preview_base(&r.text()).is_some(), "{file}?{query}");
    }
    assert_eq!(
        a.preview.scopes.live_count(),
        1,
        "the project's pages share its one live scope"
    );

    // The id spelled with an escape is still the project's, but no scope
    // is taken under a name the scoped route would never match.
    let other = app();
    let id = other.project().await;
    other.write(&id, "index.html", DECK).await;
    let spelled = id.replacen('-', "%2D", 1);
    assert_ne!(spelled, id, "project ids hold a dash");
    let r = other
        .get(&format!("/api/projects/{spelled}/raw/index.html?bridge=1"))
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.header("x-od-bridge"), None, "no bridge without a scope");
    assert_eq!(other.preview.scopes.live_count(), 0);
}

/// Reads SSE frames until one `event:` matches, returning its data JSON.
async fn next_event(body: &mut Body, name: &str, within: Duration) -> Value {
    let deadline = Instant::now() + within;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let frame = tokio::time::timeout(left, body.frame())
            .await
            .unwrap_or_else(|_| panic!("no `{name}` event within {within:?}"))
            .unwrap()
            .unwrap();
        let Ok(data) = frame.into_data() else {
            continue;
        };
        let text = String::from_utf8(data.to_vec()).unwrap();
        if !text.contains(&format!("event: {name}\n")) {
            continue;
        }
        assert!(text.contains("id: "), "{text}");
        let line = text.lines().find(|l| l.starts_with("data: ")).unwrap();
        return serde_json::from_str(&line["data: ".len()..]).unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn events_stream_ready_then_file_changed_within_300ms() {
    let _timing = TIMING.write().await;
    let a = app();
    let id = a.project().await;
    let res = a
        .app
        .clone()
        .oneshot(
            Request::get(format!("/api/projects/{id}/events"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        res.headers()[header::CONTENT_TYPE].to_str().unwrap(),
        "text/event-stream"
    );
    assert_eq!(
        res.headers()[header::CACHE_CONTROL],
        "no-cache, no-transform"
    );
    assert_eq!(res.headers()["x-accel-buffering"], "no");
    let mut body = res.into_body();
    let ready = next_event(&mut body, "ready", Duration::from_secs(2)).await;
    assert_eq!(ready, json!({ "type": "ready", "projectId": id }));
    // Let the watcher's setup noise (manifest written at creation) drain.
    tokio::time::sleep(Duration::from_millis(400)).await;

    // An agent writes straight to disk. The median of five writes, as in
    // od-preview's tests/watch.rs: one scheduler stall is not the pipeline.
    let file = a.data.join("projects").join(&id).join("index.html");
    let mut took = Vec::new();
    for round in 0..5 {
        let started = Instant::now();
        std::fs::write(&file, format!("<h1>v{round}</h1>")).unwrap();
        // A late event fails the median below; this only waits for it.
        let changed = next_event(&mut body, "file-changed", Duration::from_secs(10)).await;
        took.push(started.elapsed());
        assert_eq!(changed["path"], "index.html");
        assert_eq!(changed["kind"], if round == 0 { "add" } else { "change" });
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
    eprintln!("write → file-changed: {took:?}");
    took.sort_unstable();
    let median = took[took.len() / 2];
    // Not on the GitHub macOS runner: it wakes threads too late for the
    // budget. Outside CI only a warning: a dev Mac's `fseventsd` is shared
    // with every other build (od-preview's tests/watch.rs has the numbers).
    if cfg!(target_os = "macos") && std::env::var_os("GITHUB_ACTIONS").is_some() {
        eprintln!("300 ms budget not checked on the GitHub macOS runner: median {median:?}");
    } else if median > Duration::from_millis(300) {
        let msg = format!("median {median:?} of {took:?}");
        assert!(std::env::var("CI").as_deref() != Ok("true"), "{msg}");
        eprintln!("warning: timing budget missed outside CI: {msg}");
    }

    let r = a.get("/api/projects/nope/events").await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn creating_a_conversation_publishes_conversation_created() {
    let _timing = TIMING.read().await;
    let a = app();
    let id = a.project().await;
    let res = a
        .app
        .clone()
        .oneshot(
            Request::get(format!("/api/projects/{id}/events"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let mut body = res.into_body();
    next_event(&mut body, "ready", Duration::from_secs(2)).await;

    let r = a
        .post_json(
            &format!("/api/projects/{id}/conversations"),
            &json!({ "title": "Second idea" }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    let conversation: Value = serde_json::from_slice(&r.body).unwrap();
    let created = next_event(&mut body, "conversation-created", Duration::from_secs(2)).await;
    assert_eq!(
        created,
        json!({
            "type": "conversation-created",
            "projectId": id,
            "conversationId": conversation["conversation"]["id"],
            "title": "Second idea",
            "createdAt": conversation["conversation"]["createdAt"],
        })
    );
}

#[tokio::test]
async fn raw_documents_carry_the_no_network_csp() {
    let _timing = TIMING.read().await;
    let a = app();
    let id = a.project().await;
    a.write(&id, "index.html", DECK).await;
    for uri in [
        format!("/api/projects/{id}/raw/index.html"),
        format!("/api/projects/{id}/raw/index.html?bridge=1"),
    ] {
        let r = a.get(&uri).await;
        assert_eq!(r.status, StatusCode::OK);
        let csp = r.header("content-security-policy").unwrap_or_default();
        for directive in [
            "sandbox allow-scripts",
            "connect-src 'none'",
            "form-action 'none'",
            "base-uri 'self'",
        ] {
            assert!(csp.contains(directive), "{uri}: {directive} in {csp:?}");
        }
        assert_eq!(r.header("x-content-type-options"), Some("nosniff"));
    }
}

/// A cover (`?still=1`) is the page without its scripts under the same
/// no-network CSP: the frame fetches nothing from outside (spec: no
/// outbound network) and has no script to block (UI-020).
#[tokio::test]
async fn still_pages_drop_scripts_and_keep_the_no_network_csp() {
    let _timing = TIMING.read().await;
    let a = app();
    let id = a.project().await;
    let page = "<!doctype html><html><head><script>alert(1)</script>\
                <link rel=stylesheet href=\"https://fonts.googleapis.com/css2?family=X\"></head>\
                <body><h1>Cover</h1><img src=\"https://images.example.com/a.png\">\
                <script src=\"app.js\"></script></body></html>";
    a.write(&id, "index.html", page).await;
    let r = a
        .get(&format!("/api/projects/{id}/raw/index.html?still=1"))
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(
        r.header("content-security-policy"),
        Some(od_preview::RAW_CSP)
    );
    assert_eq!(r.header("x-content-type-options"), Some("nosniff"));
    let body = r.text();
    assert!(body.contains("<h1>Cover</h1>"), "{body}");
    assert!(!body.to_ascii_lowercase().contains("<script"), "{body}");
    for directive in [
        "img-src 'self' data: blob:",
        "font-src 'self'",
        "connect-src 'none'",
    ] {
        assert!(od_preview::RAW_CSP.contains(directive), "{directive}");
    }
    // Without `still` the page is served as it is.
    let whole = a
        .get(&format!("/api/projects/{id}/raw/index.html"))
        .await
        .text();
    assert!(whole.contains("alert(1)"), "{whole}");
}

/// A cover's frame is sandboxed (`Origin: null`) and Chromium loads its
/// `@font-face` in CORS mode with no `Referer`: the still page resolves its
/// relative URLs under the project's live scope, the one its bridged page
/// uses, so its font loads. The Studio's still page (a window hidden a
/// while) too. An author's `<base href>` stays.
#[tokio::test]
async fn a_still_page_resolves_its_assets_through_the_projects_scope() {
    let _timing = TIMING.read().await;
    let a = app();
    let id = a.project().await;
    let cover = "<!doctype html><html><head><style>@font-face{font-family:B;src:url(font.woff2)}</style>\
                 <script>alert(1)</script></head><body><h1 style=\"font-family:B\">Cover</h1></body></html>";
    a.write(&id, "deck/index.html", cover).await;
    a.write(&id, "deck/font.woff2", "wOF2").await;
    let live = a
        .get(&format!("/api/projects/{id}/raw/deck/index.html?bridge=1"))
        .await;
    let live_href = preview_base(&live.text()).unwrap();
    for query in ["still=1", "bridge=1&still=1&v=2"] {
        let r = a
            .get(&format!("/api/projects/{id}/raw/deck/index.html?{query}"))
            .await;
        assert_eq!(r.status, StatusCode::OK, "{query}");
        assert_eq!(
            r.header("content-security-policy"),
            Some(od_preview::RAW_CSP),
            "{query}"
        );
        let html = r.text();
        assert!(!html.to_ascii_lowercase().contains("<script"), "{html}");
        let href = preview_base(&html).expect("a base into the scope");
        assert_eq!(href, live_href, "{query}: the project's one live scope");
        assert!(href.ends_with("/deck/"), "{href}");
        assert!(
            html.starts_with(&format!(
                "<!doctype html><base href=\"{href}\" data-od-preview-base><html>"
            )),
            "{html}"
        );
        assert_eq!(html.matches("<base").count(), 1, "{html}");
        let font = null_origin(&a, &format!("{href}font.woff2")).await;
        assert_eq!(font.status, StatusCode::OK);
        assert_eq!(font.header("access-control-allow-origin"), Some("*"));
    }
    // A folder whose name a URL must escape: the base names it escaped,
    // and a font up one folder from the page resolves through the scope.
    let dir = a.data.join("projects").join(&id).join("My #1");
    std::fs::create_dir_all(dir.join("sub dir")).unwrap();
    std::fs::create_dir_all(dir.join("fonts")).unwrap();
    std::fs::write(
        dir.join("sub dir/index.html"),
        cover.replace("url(font.woff2)", "url(../fonts/a.woff2)"),
    )
    .unwrap();
    std::fs::write(dir.join("fonts/a.woff2"), "wOF2").unwrap();
    let html = a
        .get(&format!(
            "/api/projects/{id}/raw/My%20%231/sub%20dir/index.html?still=1"
        ))
        .await
        .text();
    let href = preview_base(&html).expect("a base into the scope");
    assert!(href.ends_with("/My%20%231/sub%20dir/"), "{href}");
    let up = href.trim_end_matches("sub%20dir/");
    let font = null_origin(&a, &format!("{up}fonts/a.woff2")).await;
    assert_eq!(font.status, StatusCode::OK, "{up}");
    assert_eq!(font.header("access-control-allow-origin"), Some("*"));
    let own = "<head><base href=\"assets/\"></head><h1>Own</h1><script>x()</script>";
    a.write(&id, "own.html", own).await;
    let body = a
        .get(&format!("/api/projects/{id}/raw/own.html?still=1"))
        .await
        .text();
    assert_eq!(body, "<head><base href=\"assets/\"></head><h1>Own</h1>");
}

/// A page over 5 MiB (images inlined as base64) is a blank cover: one is
/// not held whole, and copied, for every cover on screen.
#[tokio::test]
async fn a_still_page_over_the_limit_is_a_blank_cover() {
    let _timing = TIMING.read().await;
    let a = app();
    let id = a.project().await;
    let limit = usize::try_from(od_preview::still::MAX_STILL_BYTES).unwrap();
    assert_eq!(limit, 5 * 1024 * 1024);
    let mut page =
        String::from("<!doctype html><html><body><h1>Big</h1><img src=\"data:image/png;base64,");
    page.push_str(&"A".repeat(limit));
    page.push_str("\"><script>alert(1)</script></body></html>");
    a.write(&id, "big.html", &page).await;
    let r = a
        .get(&format!("/api/projects/{id}/raw/big.html?still=1"))
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(
        r.header("content-security-policy"),
        Some(od_preview::RAW_CSP)
    );
    let body = r.text();
    assert!(body == od_preview::still::BLANK, "{body:.80}");
    // One at the limit is still stripped.
    let mut page = String::from("<h1>Fits</h1><script>alert(1)</script>");
    page.push_str(&" ".repeat(limit - page.len()));
    a.write(&id, "fits.html", &page).await;
    let body = a
        .get(&format!("/api/projects/{id}/raw/fits.html?still=1"))
        .await
        .text();
    let page = &body[body.find('>').unwrap() + 1..];
    assert!(
        preview_base(&body).is_some()
            && page.starts_with("<h1>Fits</h1>")
            && !body.contains("alert"),
        "{body:.80}"
    );
}

/// The edit key of one preview load: in the first response for its id
/// only, and handed to the host once, never to a sandboxed frame.
#[tokio::test]
async fn edit_key_goes_to_the_first_load_and_to_the_host_once() {
    let _timing = TIMING.read().await;
    let a = app();
    let id = a.project().await;
    a.write(&id, "index.html", DECK).await;
    let kid = "load-0123456789abcdef";
    let uri = format!("/api/projects/{id}/raw/index.html?bridge=1&v=3&key={kid}");
    let first = a.get(&uri).await.text();
    let key = first
        .split("data-od-key=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("key on the bridge tag")
        .to_owned();
    assert_eq!(key.len(), 32);
    // The page fetching its own URL again: no key.
    let again = a.get(&uri).await.text();
    assert!(again.contains("<script data-od-bridge>"), "{again:.200}");
    assert!(!again.contains("data-od-key=\""));

    // A sandboxed page loading itself under an id it made up: no key, so
    // its loads chain in the bridge's reload guard.
    let minted = format!("/api/projects/{id}/raw/index.html?bridge=1&key=load-minted-by-the-page");
    for site in ["cross-site", "same-site"] {
        let own = a
            .send(
                Request::get(&minted)
                    .header("sec-fetch-site", site)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .text();
        assert!(
            own.contains("<script data-od-bridge>"),
            "{site}: {own:.200}"
        );
    }
    let host = a
        .send(
            Request::get(&minted)
                .header("sec-fetch-site", "same-origin")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .text();
    assert!(
        host.contains("data-od-key=\""),
        "the host's load of that id"
    );
    // A load the user started (address bar, bookmark): no page asked for it.
    let typed = a
        .send(
            Request::get(format!(
                "/api/projects/{id}/raw/index.html?bridge=1&key=load-typed-by-the-user"
            ))
            .header("sec-fetch-site", "none")
            .body(Body::empty())
            .unwrap(),
        )
        .await
        .text();
    assert!(typed.contains("data-od-key=\""), "a user-started load");

    let claim = format!("/api/projects/{id}/edit-keys/{kid}");
    let sandboxed = a
        .send(
            Request::post(&claim)
                .header(header::ORIGIN, "null")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(sandboxed.status, StatusCode::FORBIDDEN);
    let other = a.project().await;
    let wrong = a
        .post_json(
            &format!("/api/projects/{other}/edit-keys/{kid}"),
            &json!({}),
        )
        .await;
    assert_eq!(wrong.status, StatusCode::NOT_FOUND);
    let got = a.post_json(&claim, &json!({})).await;
    assert_eq!(got.status, StatusCode::OK, "{}", got.text());
    let got: Value = serde_json::from_slice(&got.body).unwrap();
    assert_eq!(got["key"], key);
    let raw = a.get(&format!("/api/projects/{id}/raw/index.html")).await;
    assert_eq!(
        got["page"],
        od_content::user_content::tag_of(&raw.body),
        "the tag of the source the load shows"
    );
    assert_eq!(
        a.post_json(&claim, &json!({})).await.status,
        StatusCode::NOT_FOUND,
        "taken once"
    );
}

#[tokio::test]
async fn the_hosts_first_bridged_page_is_the_projects_first_preview() {
    let _timing = TIMING.read().await;
    let a = app();
    let id = a.project().await;
    let usage = |r: Reply| serde_json::from_slice::<UsageResponse>(&r.body).unwrap();
    let fresh = usage(a.get("/api/usage").await);
    assert!(fresh.since > 0);
    assert_eq!(fresh.first_preview.projects, 0);
    assert_eq!((fresh.engaged.projects, fresh.engaged.engaged), (1, 0));

    // A missing file, a page loading itself in the sandbox, plain `raw`:
    // none of them is a preview the user saw.
    let raw = format!("/api/projects/{id}/raw/index.html");
    assert_eq!(
        a.get(&format!("{raw}?bridge=1")).await.status,
        StatusCode::NOT_FOUND
    );
    a.write(&id, "index.html", "<p>x</p>").await;
    let sandboxed = a
        .send(
            Request::get(format!("{raw}?bridge=1"))
                .header("sec-fetch-site", "cross-site")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(sandboxed.status, StatusCode::OK);
    assert_eq!(a.get(&raw).await.status, StatusCode::OK);
    assert_eq!(usage(a.get("/api/usage").await).first_preview.projects, 0);

    assert_eq!(
        a.get(&format!("{raw}?bridge=1")).await.status,
        StatusCode::OK
    );
    let seen = usage(a.get("/api/usage").await);
    assert_eq!(seen.first_preview.projects, 1);
    let first = seen.first_preview.median_ms.unwrap();
    assert!(first >= 0);
    // Later loads keep the first time.
    a.get(&format!("{raw}?bridge=1")).await;
    assert_eq!(
        usage(a.get("/api/usage").await).first_preview.median_ms,
        Some(first)
    );

    let exported = |r: Reply| {
        assert_eq!(r.status, StatusCode::OK);
        serde_json::from_slice::<Value>(&r.body).unwrap()["recorded"].clone()
    };
    let path = format!("/api/projects/{id}/exported");
    assert_eq!(exported(a.post_json(&path, &json!({})).await), json!(true));
    assert_eq!(exported(a.post_json(&path, &json!({})).await), json!(false));
    let r = a.post_json("/api/projects/nope/exported", &json!({})).await;
    assert_eq!(exported(r), json!(false), "nothing to record");
    let after = usage(a.get("/api/usage").await);
    assert_eq!((after.engaged.projects, after.engaged.engaged), (1, 1));
    assert_eq!(after.runs.total, 0);
}

#[tokio::test]
async fn setup_in_a_new_data_folder_runs_from_the_first_open_to_the_first_preview() {
    let _timing = TIMING.read().await;
    let a = app();
    let setup = || async {
        serde_json::from_slice::<UsageResponse>(&a.get("/api/usage").await.body)
            .unwrap()
            .setup
            .expect("a new data folder records setup")
    };
    let opened = setup().await;
    assert_eq!(opened.reached, 1);
    assert_eq!(opened.stopped_at, Some(SetupStep::AgentFound));
    assert_eq!(opened.took_ms, None);

    let id = a.project().await;
    let made = setup().await;
    assert_eq!(
        (made.reached, made.stopped_at),
        (4, Some(SetupStep::Preview))
    );
    a.write(&id, "index.html", "<p>x</p>").await;
    let raw = format!("/api/projects/{id}/raw/index.html?bridge=1");
    assert_eq!(a.get(&raw).await.status, StatusCode::OK);
    let done = setup().await;
    assert_eq!((done.reached, done.stopped_at), (5, None));
    let took = done.took_ms.expect("first open to first preview");
    let at =
        |s: &od_contracts::SetupUsage, step| s.steps.iter().find(|m| m.step == step).map(|m| m.at);
    assert_eq!(
        Some(took),
        at(&done, SetupStep::Preview)
            .zip(at(&done, SetupStep::Opened))
            .map(|(p, o)| p - o)
    );
}

#[tokio::test]
async fn an_automations_project_or_the_media_library_is_not_the_first_preview() {
    let _timing = TIMING.read().await;
    let a = app();
    let steps = || async {
        serde_json::from_slice::<UsageResponse>(&a.get("/api/usage").await.body)
            .unwrap()
            .setup
            .unwrap()
            .steps
            .into_iter()
            .map(|m| m.step)
            .collect::<Vec<_>>()
    };
    // Neither is a first project, so neither is a first preview.
    let (automated, _) = Store::open(DataDir::new(&a.data))
        .unwrap()
        .create_automation_project(od_contracts::CreateProjectRequest {
            name: "Routine · today".to_owned(),
            ..od_contracts::CreateProjectRequest::default()
        })
        .unwrap();
    let r = a
        .post_json(
            "/api/projects",
            &json!({ "name": "Media library", "metadata": { "intent": "media-library" } }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    let media = serde_json::from_slice::<CreateProjectResponse>(&r.body)
        .unwrap()
        .project
        .id;
    for id in [&automated.id, &media] {
        a.write(id, "index.html", "<p>x</p>").await;
        let raw = format!("/api/projects/{id}/raw/index.html?bridge=1");
        assert_eq!(a.get(&raw).await.status, StatusCode::OK);
    }
    assert_eq!(steps().await, [SetupStep::Opened]);

    let id = a.project().await;
    a.write(&id, "index.html", "<p>x</p>").await;
    let raw = format!("/api/projects/{id}/raw/index.html?bridge=1");
    assert_eq!(a.get(&raw).await.status, StatusCode::OK);
    assert_eq!(
        steps().await,
        [SetupStep::Opened, SetupStep::Project, SetupStep::Preview]
    );
}

#[tokio::test]
async fn a_react_component_in_the_frame_is_a_first_preview_but_its_export_is_not() {
    let _timing = TIMING.read().await;
    let a = app();
    let id = a.project().await;
    a.write(&id, "App.jsx", "export default () => <p>x</p>;")
        .await;
    let usage = || async {
        serde_json::from_slice::<UsageResponse>(&a.get("/api/usage").await.body)
            .unwrap()
            .first_preview
            .projects
    };
    let load = |dest: &'static str| {
        Request::get(format!("/api/projects/{id}/react/App.jsx"))
            .header("sec-fetch-site", "same-origin")
            .header("sec-fetch-dest", dest)
            .body(Body::empty())
            .unwrap()
    };
    // "Export React component as HTML" fetches the same page.
    assert_eq!(a.send(load("empty")).await.status, StatusCode::OK);
    assert_eq!(usage().await, 0);
    assert_eq!(a.send(load("iframe")).await.status, StatusCode::OK);
    assert_eq!(usage().await, 1);
}

#[tokio::test]
async fn a_recorded_first_preview_skips_the_database_on_reloads() {
    let _timing = TIMING.read().await;
    let a = app();
    let id = a.project().await;
    a.write(&id, "index.html", "<p>x</p>").await;
    let page = format!("/api/projects/{id}/raw/index.html?bridge=1");
    let marks = |sql: &str| {
        Store::open(DataDir::new(&a.data))
            .unwrap()
            .with_conn(|c| Ok(c.execute(sql, [])?))
            .unwrap()
    };
    a.get(&page).await;
    assert_eq!(marks("DELETE FROM usage_marks"), 1);
    // The process remembers the project: the reload writes nothing.
    assert_eq!(a.get(&page).await.status, StatusCode::OK);
    assert_eq!(marks("DELETE FROM usage_marks"), 0);
}

/// QA-085 and QA-086: a page Contour cannot read. The frame's own load gets
/// a short HTML page in plain words (no JSON, no status, no "daemon"); an
/// API call (the Lint panel's) gets a code that says "read".
#[cfg(unix)]
#[tokio::test]
async fn an_unreadable_page_reads_as_words_in_the_frame_and_as_a_read_refusal_to_the_api() {
    use std::os::unix::fs::PermissionsExt as _;
    let _timing = TIMING.read().await;
    let a = app();
    let id = a.project().await;
    a.write(&id, "index.html", "<p>x</p>").await;
    let p = a.preview_url(&id, "index.html").await;
    let page = a.data.join("projects").join(&id).join("index.html");
    std::fs::set_permissions(&page, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read(&page).is_ok() {
        return; // running as root: nothing is refused
    }
    let get = |uri: String, headers: &[(&str, &str)]| {
        let mut req = Request::get(uri);
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        req.body(Body::empty()).unwrap()
    };
    let frame = [
        ("sec-fetch-dest", "iframe"),
        ("sec-fetch-mode", "navigate"),
        ("accept", "text/html,application/xhtml+xml,*/*;q=0.8"),
    ];
    let raw = format!("/api/projects/{id}/raw/index.html");
    let mut replies = vec![
        a.send(get(format!("{raw}?bridge=1&v=0"), &frame)).await,
        a.send(get(p.url.clone(), &frame)).await,
        a.send(get(raw.clone(), &[("accept", "text/html")])).await,
        a.send(get(raw.clone(), &[("sec-fetch-dest", "document")]))
            .await,
    ];
    let api = [
        a.get(&format!("{raw}?bridge=1")).await,
        a.get(&p.url).await,
        a.get(&format!("/api/projects/{id}/lint/index.html")).await,
    ];
    std::fs::set_permissions(&page, std::fs::Permissions::from_mode(0o644)).unwrap();

    for (i, r) in replies.drain(..).enumerate() {
        let text = r.text();
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{i}: {text}");
        assert!(
            r.header("content-type").unwrap().starts_with("text/html"),
            "{i}: {:?}",
            r.header("content-type")
        );
        assert!(text.contains("permission to read"), "{i}: {text}");
        for bad in ["{\"error", "403", "HTTP", "daemon", "write", "NO_"] {
            assert!(!text.contains(bad), "{i}: {bad:?} in {text}");
        }
        assert!(r.header("content-security-policy").is_some(), "{i}");
    }
    for (i, r) in api.iter().enumerate() {
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{i}: {}", r.text());
        let body: Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(body["error"]["code"], "NO_READ_PERMISSION", "{i}: {body}");
    }
}

/// `GET` with `Origin: null` and no `Referer`: what Chromium sends for a
/// font or a module script of the sandboxed preview frame.
async fn null_origin(a: &App, uri: &str) -> Reply {
    a.send(
        Request::get(uri)
            .header(header::ORIGIN, "null")
            .body(Body::empty())
            .unwrap(),
    )
    .await
}

/// #430: the preview frame's assets resolve through the scope in its
/// `<base href>`, and a scope the daemon gave out for the project is what
/// lets a null origin read them, with or without `Referer`. `raw` itself
/// answers no CORS to a null origin without the project's page as
/// `Referer`, and a scope of another project or none reads nothing.
#[tokio::test]
async fn only_the_frames_scope_lets_a_null_origin_read() {
    let _timing = TIMING.read().await;
    let a = app();
    let id = a.project().await;
    let other = a.project().await;
    a.write(&id, "index.html", DECK).await;
    a.write(&id, "font.woff2", "wOF2").await;
    a.write(&other, "font.woff2", "wOF2").await;
    let page = a
        .get(&format!("/api/projects/{id}/raw/index.html?bridge=1&v=1"))
        .await;
    let page_cors = null_origin(
        &a,
        &format!("/api/projects/{id}/raw/index.html?bridge=1&v=1"),
    )
    .await;
    assert_eq!(
        page_cors.header("access-control-allow-origin"),
        None,
        "the page itself"
    );
    let html = page.text();
    let base_at = html.find("<base href=\"").unwrap();
    let href = html[base_at + 12..].split('"').next().unwrap().to_owned();

    let asset = null_origin(&a, &format!("{href}font.woff2")).await;
    assert_eq!(asset.status, StatusCode::OK);
    assert_eq!(
        asset.header("access-control-allow-origin"),
        Some("*"),
        "through the frame's scope"
    );
    assert_eq!(asset.header("vary"), Some("Origin, Referer"));

    let raw = null_origin(&a, &format!("/api/projects/{id}/raw/font.woff2")).await;
    assert_eq!(raw.status, StatusCode::OK);
    assert_eq!(
        raw.header("access-control-allow-origin"),
        None,
        "raw without the page as Referer"
    );

    let token = href.split('/').nth(5).unwrap();
    let elsewhere = null_origin(
        &a,
        &format!("/api/projects/{other}/preview/{token}/font.woff2"),
    )
    .await;
    assert_eq!(
        elsewhere.status,
        StatusCode::NOT_FOUND,
        "a scope is its project's"
    );
    assert_eq!(elsewhere.header("access-control-allow-origin"), None);
    let made_up = null_origin(
        &a,
        &format!("/api/projects/{id}/preview/0123456789abcdef/font.woff2"),
    )
    .await;
    assert_eq!(made_up.status, StatusCode::NOT_FOUND);
    assert_eq!(made_up.header("access-control-allow-origin"), None);
}

/// A page Contour cannot open keeps no scope, whichever way it would have
/// carried one: a page over 2 MiB (the `<base>` alone, `large_page`), a
/// small one (the bridge) and a cover (`still=1`). `stat` still finds the
/// file; only opening it fails.
#[cfg(unix)]
#[tokio::test]
async fn a_page_that_cannot_be_opened_keeps_no_scope() {
    use std::os::unix::fs::PermissionsExt as _;
    let _timing = TIMING.read().await;
    let a = app();
    let id = a.project().await;
    let dir = a.data.join("projects").join(&id);
    let big = format!("<html><body>{}</body></html>", "x".repeat(2 * 1024 * 1024));
    std::fs::write(dir.join("big.html"), &big).unwrap();
    a.write(&id, "index.html", DECK).await;
    for file in ["big.html", "index.html"] {
        std::fs::set_permissions(dir.join(file), std::fs::Permissions::from_mode(0o000)).unwrap();
    }
    if std::fs::read(dir.join("big.html")).is_ok() {
        return; // running as root: nothing is refused
    }
    let mut got = Vec::new();
    for (file, query) in [
        ("big.html", "bridge=1"),
        ("big.html", "bridge=1&v=2"),
        ("index.html", "bridge=1"),
        ("index.html", "still=1"),
    ] {
        let r = a
            .get(&format!("/api/projects/{id}/raw/{file}?{query}"))
            .await;
        got.push((file, query, r.status, a.preview.scopes.live_count()));
    }
    for file in ["big.html", "index.html"] {
        std::fs::set_permissions(dir.join(file), std::fs::Permissions::from_mode(0o644)).unwrap();
    }
    for (file, query, status, live) in got {
        assert_eq!(status, StatusCode::FORBIDDEN, "{file}?{query}");
        assert_eq!(live, 0, "{file}?{query} keeps no scope");
    }
    // Readable again, the large page gets its scope.
    let r = a
        .get(&format!("/api/projects/{id}/raw/big.html?bridge=1"))
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(preview_base(&r.text()).is_some());
    assert_eq!(a.preview.scopes.live_count(), 1);
}
