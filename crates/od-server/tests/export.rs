//! Export and active-context routes through the real handlers, with a fake
//! renderer (the Chrome path is covered in `od-render-cdp/tests/chrome.rs`).

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use crate::common;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use base64::Engine;
use futures_util::future::BoxFuture;
use http_body_util::BodyExt;
use od_content::ContentRoots;
use od_contracts::CreateProjectRequest;
use od_export::image::{png_size, solid_png};
use od_export::renderer::MAX_PAGE_HEIGHT;
use od_export::{
    Capture, CaptureOptions, DeckMode, ImageFormat, PageFit, Printed, RenderError, RenderResult,
    RenderTarget, Renderer, Slides, fit_page,
};
use od_server::AppState;
use od_server::routes::export::routes_with;
use serde_json::{Value, json};
use std::io::Read;
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

/// Renders `.slide` count from the bundled HTML it is handed; records it.
#[derive(Default)]
struct Fake {
    seen: Mutex<Vec<String>>,
    /// File name of each page it loaded (Chrome titles a PDF after it).
    names: Mutex<Vec<String>>,
    unavailable: bool,
}

impl Fake {
    fn load(&self, target: &RenderTarget) -> RenderResult<usize> {
        if self.unavailable {
            return Err(RenderError::Unavailable("this export needs Chrome".into()));
        }
        let html = std::fs::read_to_string(&target.html_path).unwrap();
        let name = target.html_path.file_name().unwrap().to_string_lossy();
        self.names.lock().unwrap().push(name.into_owned());
        let slides = html.matches("class=\"slide\"").count();
        self.seen.lock().unwrap().push(html);
        Ok(slides)
    }

    /// The page's scroll height: `data-page-height` on it, else 2,000 px.
    fn page_height(&self) -> u32 {
        let seen = self.seen.lock().unwrap();
        let html = seen.last().map_or("", String::as_str);
        html.split("data-page-height=\"")
            .nth(1)
            .and_then(|r| r.split('"').next())
            .and_then(|n| n.parse().ok())
            .unwrap_or(2_000)
    }
}

impl Fake {
    /// A page with `data-late` on it was still adding content.
    fn is_late(&self) -> bool {
        let seen = self.seen.lock().unwrap();
        seen.last().is_some_and(|html| html.contains("data-late"))
    }
}

impl Renderer for Fake {
    fn render_slides<'a>(
        &'a self,
        target: &'a RenderTarget,
        mode: DeckMode,
    ) -> BoxFuture<'a, RenderResult<Slides>> {
        Box::pin(async move {
            let n = self.load(target)?;
            if mode == DeckMode::Deck && n == 0 {
                return Err(RenderError::NotADeck);
            }
            let deck = n > 0 && mode != DeckMode::Page;
            let count = if deck { n } else { 2 };
            let fit = fit_page(self.page_height(), MAX_PAGE_HEIGHT);
            Ok(Slides {
                cut: (!deck && fit.cut_at.is_some()).then_some(PageFit { scale: 1.0, ..fit }),
                late: self.is_late(),
                deck,
                width: target.width,
                height: target.height,
                images: (0..count)
                    .map(|i| {
                        solid_png(
                            target.width,
                            target.height,
                            [u8::try_from(i * 40).unwrap(), 0, 0],
                        )
                        .unwrap()
                    })
                    .collect(),
            })
        })
    }
    common::unsupported!(render_frames);
    fn print_pdf<'a>(
        &'a self,
        target: &'a RenderTarget,
        _: DeckMode,
    ) -> BoxFuture<'a, RenderResult<Printed>> {
        Box::pin(async move {
            let n = self.load(target)?.max(1);
            let pages: Vec<Vec<u8>> = (0..n).map(|_| solid_png(16, 9, [0; 3]).unwrap()).collect();
            Ok(Printed {
                bytes: od_export::pdf::pngs_to_pdf(&pages).unwrap(),
                late: self.is_late(),
            })
        })
    }
    fn capture_page<'a>(
        &'a self,
        target: &'a RenderTarget,
        opts: CaptureOptions,
    ) -> BoxFuture<'a, RenderResult<Capture>> {
        Box::pin(async move {
            self.load(target)?;
            let fit = fit_page(self.page_height(), opts.format.max_page_image());
            // Chrome answers in the asked format; a WebP header stands in.
            let bytes = match opts.format {
                ImageFormat::Webp => b"RIFF\0\0\0\0WEBPVP8 ".to_vec(),
                ImageFormat::Jpeg => b"\xff\xd8\xff".to_vec(),
                ImageFormat::Png => solid_png(target.width, 2_000, [1, 2, 3]).unwrap(),
            };
            Ok(Capture {
                bytes,
                fit,
                late: self.is_late(),
            })
        })
    }
}

struct Harness {
    _tmp: tempfile::TempDir,
    state: AppState,
    fake: Arc<Fake>,
    app: Router,
}

fn harness_with(fake: Fake) -> Harness {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let empty = tmp.path().join("content");
    let state = common::state(&data, ContentRoots::bundled(&empty), &empty);
    let fake = Arc::new(fake);
    let app = routes_with(Arc::clone(&fake) as Arc<dyn Renderer>).with_state(state.clone());
    Harness {
        _tmp: tmp,
        state,
        fake,
        app,
    }
}

fn harness() -> Harness {
    harness_with(Fake::default())
}

struct Reply {
    status: StatusCode,
    headers: axum::http::HeaderMap,
    body: Vec<u8>,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|_| panic!("json: {}", String::from_utf8_lossy(&self.body)))
    }
    fn header(&self, name: impl axum::http::header::AsHeaderName) -> &str {
        self.headers.get(name).unwrap().to_str().unwrap()
    }
}

impl Harness {
    fn project(&self, name: &str) -> String {
        let (p, _) = self
            .state
            .store
            .create_project(CreateProjectRequest {
                name: name.to_owned(),
                ..CreateProjectRequest::default()
            })
            .unwrap();
        p.id
    }

    fn file(&self, project: &str, name: &str, body: impl AsRef<[u8]>) {
        self.state
            .store
            .write_file(project, name, body.as_ref(), true, None)
            .unwrap();
    }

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

    async fn post(&self, uri: &str, body: Value) -> Reply {
        self.send(
            Request::post(uri)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
    }
}

const DECK: &str = r#"<!doctype html><html><head><link rel="stylesheet" href="deck.css"></head><body>
<section class="slide"><img src="img/a.png"></section>
<section class="slide"></section>
<section class="slide"></section>
<section class="slide"></section>
<section class="slide"></section>
</body></html>"#;

fn deck_project(h: &Harness) -> String {
    let id = h.project("Bản đồ deck");
    h.file(&id, "index.html", DECK);
    h.file(&id, "deck.css", "body{background:url(img/a.png)}");
    h.file(&id, "img/a.png", solid_png(4, 4, [9, 9, 9]).unwrap());
    id
}

fn zip_names(bytes: &[u8]) -> Vec<String> {
    let mut names: Vec<String> = zip::ZipArchive::new(std::io::Cursor::new(bytes))
        .unwrap()
        .file_names()
        .map(|n| n.unwrap().into_owned())
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn archive_streams_project_and_subfolder() {
    let h = harness();
    let id = deck_project(&h);
    h.file(&id, "docs/readme.md", "# hi");

    let r = h.get(&format!("/api/projects/{id}/archive")).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.header(header::CONTENT_TYPE), "application/zip");
    assert!(
        r.header(header::CONTENT_DISPOSITION)
            .contains("filename*=UTF-8''B%E1%BA%A3n")
    );
    // The hidden .open-design manifest stays out.
    assert_eq!(
        zip_names(&r.body),
        ["deck.css", "docs/readme.md", "img/a.png", "index.html"]
    );
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(&r.body[..])).unwrap();
    let mut html = String::new();
    zip.by_name("index.html")
        .unwrap()
        .read_to_string(&mut html)
        .unwrap();
    assert_eq!(html, DECK);

    let r = h
        .get(&format!("/api/projects/{id}/archive?root=docs"))
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(
        r.header(header::CONTENT_DISPOSITION)
            .starts_with("attachment; filename=\"docs.zip\"")
    );
    assert_eq!(zip_names(&r.body), ["readme.md"]);

    assert_eq!(
        h.get(&format!("/api/projects/{id}/archive?root=nope"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        h.get(&format!("/api/projects/{id}/archive?root=../x"))
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        h.get("/api/projects/missing/archive").await.status,
        StatusCode::NOT_FOUND
    );
}

/// #662: a ZIP holds the folders the files panel does not list, whole or
/// of one folder, and names what it leaves out.
#[tokio::test]
async fn a_zip_holds_what_the_files_panel_does_not_list() {
    let h = harness();
    let id = h.project("Site");
    for name in [
        "index.html",
        "vendor/theme.css",
        "dist/app.js",
        "build/app.js",
        "out/app.js",
        "site/vendor/a.js",
        "site/node_modules/p/i.js",
        "node_modules/p/i.js",
    ] {
        h.file(&id, name, name);
    }
    let dir = h.state.store.data_dir().projects_dir().join(&id);
    for name in [".od/a", ".checkpoints/baseline.json", ".git/config"] {
        std::fs::create_dir_all(dir.join(name).parent().unwrap()).unwrap();
        std::fs::write(dir.join(name), "x").unwrap();
    }
    #[cfg(unix)]
    {
        let outside = h.state.store.data_dir().root().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret.css"), "SECRET").unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("vendor/link")).unwrap();
    }
    let header = od_contracts::left_out::HEADER;
    let left = |r: &Reply| {
        let l = od_contracts::left_out::LeftOut::parse(r.header(header)).unwrap();
        l.paths
    };
    let url = format!("/api/projects/{id}/archive");

    let r = h.get(&url).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(
        zip_names(&r.body),
        [
            "build/app.js",
            "dist/app.js",
            "index.html",
            "out/app.js",
            "site/vendor/a.js",
            "vendor/theme.css"
        ]
    );
    let mut expected = vec!["node_modules", "site/node_modules", ".git"];
    if cfg!(unix) {
        expected.insert(0, "vendor/link");
    }
    assert_eq!(left(&r), expected);

    // One folder: its own files, and only what it leaves out itself.
    let r = h.get(&format!("{url}?root=site")).await;
    assert_eq!(zip_names(&r.body), ["vendor/a.js"]);
    assert_eq!(left(&r), ["site/node_modules"]);
    let r = h.get(&format!("{url}?root=dist")).await;
    assert_eq!(zip_names(&r.body), ["app.js"]);
    assert!(!r.headers.contains_key(header), "nothing left out");
    // A folder that is left out, or in one that is: empty, and said.
    for root in ["node_modules", "node_modules/p"] {
        let r = h.get(&format!("{url}?root={root}")).await;
        assert_eq!(zip_names(&r.body), Vec::<String>::new());
        assert_eq!(left(&r), ["node_modules"], "{root}");
    }

    // Larger than the client can take: refused before the first byte, with
    // what takes the room. No limit asked for, none held (`od export`).
    h.file(&id, "target/big.bin", vec![7; 4_000]);
    assert_eq!(h.get(&url).await.status, StatusCode::OK);
    for (query, status) in [
        ("?maxBytes=100000", StatusCode::OK),
        ("?maxBytes=3000", StatusCode::PAYLOAD_TOO_LARGE),
        ("?root=target&maxBytes=3000", StatusCode::PAYLOAD_TOO_LARGE),
        ("?root=dist&maxBytes=3000", StatusCode::OK),
    ] {
        let r = h.get(&format!("{url}{query}")).await;
        assert_eq!(r.status, status, "{query}");
        if status != StatusCode::OK {
            let error = &r.json()["error"];
            assert_eq!(error["code"], "ARCHIVE_TOO_LARGE");
            assert_eq!(error["params"]["largest"], "target");
        }
    }
}

/// The files an HTML export cannot hold are named from the folders the
/// panel hides too: the ZIP it advises has them (#662).
#[tokio::test]
async fn an_html_export_names_a_script_file_in_a_hidden_folder() {
    let h = harness();
    let id = h.project("Site");
    let page = "<body><script>new Image().src = 'vendor/tea.png'</script></body>";
    h.file(&id, "index.html", page);
    h.file(&id, "vendor/tea.png", solid_png(4, 4, [9, 9, 9]).unwrap());
    let url = format!("/api/projects/{id}/export/html");
    let r = h.post(&url, json!({"fileName": "index.html"})).await;
    assert_eq!(r.status, StatusCode::OK);
    let missing = r.header(od_contracts::missing_files::HEADER);
    let missing = od_contracts::missing_files::MissingFiles::parse(missing).unwrap();
    assert_eq!(missing.files, ["vendor/tea.png"]);

    // A folder no one may read says nothing against the others.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        h.file(&id, "build/pgdata/base", "x");
        let dir = h.state.store.data_dir().projects_dir().join(&id);
        let mode = |m| {
            let to = std::fs::Permissions::from_mode(m);
            std::fs::set_permissions(dir.join("build/pgdata"), to).unwrap();
        };
        mode(0o000);
        let r = h.post(&url, json!({"fileName": "index.html"})).await;
        mode(0o755);
        assert_eq!(r.status, StatusCode::OK);
        assert_eq!(
            r.header(od_contracts::missing_files::HEADER),
            "total=1; files=vendor/tea.png"
        );
    }
}

#[tokio::test]
async fn html_export_is_self_contained() {
    let h = harness();
    let id = deck_project(&h);
    let r = h
        .post(
            &format!("/api/projects/{id}/export/html"),
            json!({ "fileName": "index.html" }),
        )
        .await;
    assert_eq!(
        r.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&r.body)
    );
    assert_eq!(r.header(header::CONTENT_TYPE), "text/html; charset=utf-8");
    assert_eq!(
        r.header(header::CONTENT_SECURITY_POLICY),
        "sandbox allow-scripts"
    );
    assert_eq!(r.header("x-open-design-external-dependencies"), "0");
    assert!(
        r.header(header::CONTENT_DISPOSITION)
            .contains("filename=\"index.html\"")
    );
    let html = String::from_utf8(r.body).unwrap();
    assert!(
        !html.contains("img/a.png") && !html.contains("deck.css"),
        "{html}"
    );
    assert!(html.contains(r#"href="data:text/css;charset=utf-8;base64,"#));

    // Without fileName the project's entryFile is used; none set here.
    let r = h
        .post(&format!("/api/projects/{id}/export/html"), json!({}))
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
}

/// #661: the file cannot hold what the page's scripts load, and the answer
/// names those files; a hidden file is not named.
#[tokio::test]
async fn an_html_export_names_the_files_its_scripts_load() {
    let h = harness();
    let id = deck_project(&h);
    let uri = format!("/api/projects/{id}/export/html");
    let export = |name: &'static str| h.post(&uri, json!({ "fileName": name }));
    let header = od_contracts::missing_files::HEADER;
    let r = export("index.html").await;
    assert!(r.headers.get(header).is_none(), "{:?}", r.headers);

    h.file(
        &id,
        "site/menu.html",
        r#"<!doctype html><div id="menu"></div><script>
const items = [{ t: 'Tea', img: '../img/tea.png' }];
menu.innerHTML = items.map(i => `<img src="${i.img}">`).join('');
menu.style.backgroundImage = "url('../img/n%E1%BB%81n.png')";
extra.src = '../.env.json';
</script>"#,
    );
    h.file(&id, "img/tea.png", solid_png(4, 4, [1, 2, 3]).unwrap());
    h.file(&id, "img/nền.png", solid_png(4, 4, [1, 2, 3]).unwrap());
    let project = h.state.store.get_project(&id).unwrap();
    let dir = h.state.store.project_root(&project).unwrap().dir;
    std::fs::write(dir.join(".env.json"), "{}").unwrap();
    let r = export("site/menu.html").await;
    assert_eq!(r.status, StatusCode::OK);
    let missing = od_contracts::missing_files::MissingFiles::parse(r.header(header)).unwrap();
    assert_eq!(missing.files, ["img/nền.png", "img/tea.png"]);
    assert_eq!(missing.total, 2);
}

/// A file the page loads where its type is of no use stays out of the file,
/// and the answer names it with those the scripts load, each once. Files the page can
/// use are in it, though the project knows no type for a font or captions.
#[tokio::test]
async fn an_html_export_holds_no_text_file_the_page_loads_and_names_it() {
    let h = harness();
    let id = h.project("Site");
    h.file(
        &id,
        "index.html",
        r#"<!doctype html><style>@font-face{font-family:X;src:url(own.woff2)}
p{background:url(data/notes.json)}</style><object data="data/plan.md"></object>
<video><track src="talk.vtt"></video><iframe src="menu.html"></iframe>
<script>new Image().src = 'tea.png'; fetch('data/plan.md')</script>"#,
    );
    let (font, talk) = (&b"wOF2\0\x01\0\0"[..], &b"WEBVTT\n"[..]);
    h.file(&id, "own.woff2", font);
    h.file(&id, "talk.vtt", talk);
    h.file(&id, "menu.html", "<p>menu</p>");
    h.file(&id, "tea.png", solid_png(4, 4, [1, 2, 3]).unwrap());
    let texts = [
        ("data/notes.json", "[\"for us\"]"),
        ("data/plan.md", "for us"),
    ];
    for (path, text) in texts {
        h.file(&id, path, text);
    }
    let r = h
        .post(
            &format!("/api/projects/{id}/export/html"),
            json!({"fileName": "index.html"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(
        r.header(od_contracts::missing_files::HEADER),
        "total=3; files=data/notes.json,data/plan.md,tea.png"
    );
    let html = String::from_utf8(r.body).unwrap();
    let encoded = |bytes: &[u8]| base64::engine::general_purpose::STANDARD.encode(bytes);
    for held in [font, talk] {
        assert!(html.contains(&encoded(held)), "{html}");
    }
    assert!(html.contains(r#"<iframe src="data:text/html"#), "{html}");
    for (path, text) in texts {
        assert!(!html.contains(&encoded(text.as_bytes())), "{path}: {html}");
    }
}

/// A file is named once, whether a tag loads it, a script names it, or both.
#[tokio::test]
async fn an_html_export_names_a_missing_file_once() {
    let h = harness();
    let id = h.project("Site");
    h.file(&id, "notes.json", "[]");
    let tag = r#"<object data="notes.json"></object>"#;
    let script = "<script>fetch('notes.json')</script>";
    for page in [tag, script, &format!("{tag}{script}")] {
        h.file(&id, "index.html", page);
        let url = format!("/api/projects/{id}/export/html");
        let r = h.post(&url, json!({"fileName": "index.html"})).await;
        let header = r.header(od_contracts::missing_files::HEADER);
        assert_eq!(header, "total=1; files=notes.json", "{page}");
    }
}

/// #664, both URLs of the issue.
#[tokio::test]
async fn an_html_export_takes_a_srcset_url_with_a_comma() {
    let h = harness();
    let id = deck_project(&h);
    let mut refused = Vec::new();
    for url in [
        "https://res.cloudinary.com/demo/image/upload/w_400,h_300/a.jpg",
        "data:image/png;base64,iVBORw0KGgo=",
    ] {
        let srcset = format!(r#"srcset="{url} 1x""#);
        h.file(
            &id,
            "photo.html",
            format!(r#"<img src="img/a.png" {srcset}>"#),
        );
        let r = h
            .post(
                &format!("/api/projects/{id}/export/html"),
                json!({ "fileName": "photo.html" }),
            )
            .await;
        let html = String::from_utf8(r.body).unwrap();
        if !html.contains(&srcset) {
            refused.push(format!("{} {html}", r.status));
        }
    }
    assert!(refused.is_empty(), "{refused:#?}");
}

#[tokio::test]
async fn html_export_errors_map_to_statuses() {
    let h = harness();
    let id = deck_project(&h);
    // Entry over 2 MiB → 413 with the limit named.
    h.file(
        &id,
        "big.html",
        format!("<p>{}</p>", "x".repeat(2 * 1024 * 1024)),
    );
    let r = h
        .post(
            &format!("/api/projects/{id}/export/html"),
            json!({ "fileName": "big.html" }),
        )
        .await;
    assert_eq!(r.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(r.json()["error"]["code"], "FILE_TOO_LARGE");
    assert_eq!(
        r.json()["error"]["params"],
        json!({ "name": "big.html", "maxMb": "2" })
    );
    assert_eq!(
        r.json()["error"]["details"],
        json!({ "kind": "limit-exceeded", "limit": "entryBytes" })
    );
    // Not HTML → 415; missing file → 404; missing project → 404.
    let r = h
        .post(
            &format!("/api/projects/{id}/export/html"),
            json!({ "fileName": "deck.css" }),
        )
        .await;
    assert_eq!(r.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    let r = h
        .post(
            &format!("/api/projects/{id}/export/html"),
            json!({ "fileName": "nope.html" }),
        )
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = h
        .post(
            "/api/projects/missing/export/html",
            json!({ "fileName": "index.html" }),
        )
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert_eq!(r.json()["error"]["code"], "PROJECT_NOT_FOUND");
}

/// #693: one picture that is not there costs the page nothing else. Every
/// still export makes its file and names what the project does not have, in
/// the page or in its stylesheet, a link out of the project too.
#[tokio::test]
async fn every_still_export_names_the_files_the_project_does_not_have() {
    let h = harness();
    let id = deck_project(&h);
    let absent = od_contracts::missing_files::ABSENT_HEADER;
    let missing = od_contracts::missing_files::HEADER;
    let kinds = [
        ("html", json!({})),
        ("image", json!({ "deck": false })),
        ("image", json!({ "deck": false, "imageFormat": "jpeg" })),
        ("image", json!({ "deck": false, "imageFormat": "webp" })),
        ("image", json!({ "index": 0 })),
        ("pdf", json!({})),
        ("pdf-image", json!({})),
        ("pptx", json!({})),
    ];
    let export = async |kind: &str, body: &Value| {
        let mut body = body.clone();
        body["fileName"] = json!("index.html");
        let r = h
            .post(&format!("/api/projects/{id}/export/{kind}"), body)
            .await;
        let said = String::from_utf8_lossy(&r.body[..r.body.len().min(300)]).into_owned();
        assert_eq!(r.status, StatusCode::OK, "{kind}: {said}");
        r
    };
    for (kind, body) in &kinds {
        let r = export(kind, body).await;
        assert!(!r.headers.contains_key(absent), "{kind}: a whole page");
    }

    h.file(
        &id,
        "index.html",
        DECK.replace(
            "</body>",
            r#"<img src="img/trà.png"><img src="img/trà.png"><img src="../../tea.png"><img src="out/tea.png"></body>"#,
        ),
    );
    h.file(
        &id,
        "deck.css",
        "@import 'gone.css'; p{background:url(img/bg.png)}",
    );
    let mut expected = vec!["../../tea.png", "gone.css", "img/bg.png", "img/trà.png"];
    #[cfg(unix)]
    {
        let project = h.state.store.get_project(&id).unwrap();
        let dir = h.state.store.project_root(&project).unwrap().dir;
        std::os::unix::fs::symlink(h._tmp.path(), dir.join("out")).unwrap();
    }
    expected.push("out/tea.png");
    for (kind, body) in &kinds {
        let r = export(kind, body).await;
        let named = od_contracts::missing_files::MissingFiles::parse(r.header(absent)).unwrap();
        assert_eq!(named.files, expected, "{kind}");
        assert!(!r.headers.contains_key(missing), "{kind}: no ZIP has them");
    }
    let html = String::from_utf8(export("html", &json!({})).await.body).unwrap();
    let picture = solid_png(4, 4, [9, 9, 9]).unwrap();
    let picture = base64::engine::general_purpose::STANDARD.encode(picture);
    assert!(html.contains(&picture), "the picture that is there: {html}");
    assert!(!html.contains("tr\u{e0}.png"), "{html}");
}

/// #693: what still stops an export says so with a code and the values the
/// UI words it with, never a general code with English after it.
#[tokio::test]
async fn a_refused_export_has_a_code_and_values_of_its_own() {
    let h = harness();
    let id = deck_project(&h);
    let project = h.state.store.get_project(&id).unwrap();
    let dir = h.state.store.project_root(&project).unwrap().dir;
    h.file(&id, "latin.css", b"p::after{content:'\xe0'}");
    h.file(&id, "a.css", "@import 'b.css';");
    h.file(&id, "b.css", "@import 'c.css';");
    h.file(&id, "c.css", "@import 'b.css';");
    std::fs::File::create(dir.join("big.png"))
        .unwrap()
        .set_len(od_export::standalone::MAX_ASSET_BYTES + 1)
        .unwrap();
    let css = |name: &str| format!(r#"<link rel="stylesheet" href="{name}">"#);
    let mut cases = vec![
        (
            r#"<img src="big.png">"#.to_owned(),
            StatusCode::PAYLOAD_TOO_LARGE,
            "FILE_TOO_LARGE",
            json!({ "name": "big.png", "maxMb": "50" }),
        ),
        (
            css("latin.css"),
            StatusCode::UNPROCESSABLE_ENTITY,
            "EXPORT_FILE_NOT_TEXT",
            json!({ "name": "latin.css" }),
        ),
        (
            css("a.css"),
            StatusCode::BAD_REQUEST,
            "EXPORT_STYLES_CIRCULAR",
            json!({ "files": "b.css → c.css → b.css" }),
        ),
    ];
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let locked = dir.join("locked.png");
        std::fs::write(&locked, solid_png(4, 4, [1, 2, 3]).unwrap()).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        // Root reads every file.
        if std::fs::read(&locked).is_err() {
            cases.push((
                r#"<img src="locked.png">"#.to_owned(),
                StatusCode::UNPROCESSABLE_ENTITY,
                "EXPORT_FILE_UNREADABLE",
                json!({ "name": "locked.png" }),
            ));
        }
    }
    for (page, status, code, params) in cases {
        h.file(&id, "index.html", &page);
        for kind in ["html", "image", "pdf"] {
            let url = format!("/api/projects/{id}/export/{kind}");
            let r = h.post(&url, json!({ "fileName": "index.html" })).await;
            let error = &r.json()["error"];
            assert_eq!(r.status, status, "{kind} {page}: {error}");
            assert_eq!(error["code"], code, "{kind} {page}: {error}");
            assert_eq!(error["params"], params, "{kind} {page}: {error}");
        }
    }
}

/// Chrome titles a printed PDF after the page's file name, so the page is
/// rendered under the exported file's name, not a generic `index.html`.
#[tokio::test]
async fn a_pdf_is_rendered_under_its_file_name() {
    let h = harness();
    let id = h.project("Site");
    h.file(&id, "landing.html", "<!doctype html><p>Hi</p>");

    let r = h
        .post(
            &format!("/api/projects/{id}/export/pdf"),
            json!({ "fileName": "landing.html" }),
        )
        .await;

    assert_eq!(
        r.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&r.body)
    );
    assert_eq!(*h.fake.names.lock().unwrap(), ["landing.html"]);
}

#[tokio::test]
async fn visual_exports_assemble_renderer_output() {
    let h = harness();
    let id = deck_project(&h);
    let body = json!({ "fileName": "index.html", "title": "Q3 deck" });

    let r = h
        .post(
            &format!("/api/projects/{id}/export/pdf-image"),
            body.clone(),
        )
        .await;
    assert_eq!(
        r.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&r.body)
    );
    assert_eq!(r.header(header::CONTENT_TYPE), "application/pdf");
    assert!(
        r.header(header::CONTENT_DISPOSITION)
            .contains("filename=\"Q3 deck.pdf\"")
    );
    assert_eq!(
        lopdf::Document::load_mem(&r.body)
            .unwrap()
            .get_pages()
            .len(),
        5
    );

    let r = h
        .post(&format!("/api/projects/{id}/export/pdf"), body.clone())
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(
        lopdf::Document::load_mem(&r.body)
            .unwrap()
            .get_pages()
            .len(),
        5
    );

    let r = h
        .post(&format!("/api/projects/{id}/export/pptx"), body.clone())
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.header(header::CONTENT_TYPE), od_export::pptx::PPTX_MIME);
    assert_eq!(od_export::pptx::count_slides(&r.body).unwrap(), (5, 5));

    let r = h
        .post(
            &format!("/api/projects/{id}/export/image"),
            json!({ "fileName": "index.html", "index": 2 }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.header(header::CONTENT_TYPE), "image/png");
    assert_eq!(png_size(&r.body), Some((1920, 1080)));
    // No index: the deck stitched top to bottom.
    let r = h
        .post(
            &format!("/api/projects/{id}/export/image"),
            json!({ "fileName": "index.html" }),
        )
        .await;
    assert_eq!(png_size(&r.body), Some((1920, 5 * 1080)));
    let r = h
        .post(
            &format!("/api/projects/{id}/export/image"),
            json!({ "fileName": "index.html", "index": 9 }),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);

    // The renderer was handed a bundle with nothing left to fetch.
    let seen = h.fake.seen.lock().unwrap();
    assert!(!seen.is_empty());
    assert!(
        seen.iter()
            .all(|html| !html.contains("img/a.png") && !html.contains("\"deck.css\""))
    );
    drop(seen);
    // Scratch folders are removed after each export.
    let scratch = h.state.store.data_dir().root().join("export-render");
    assert_eq!(std::fs::read_dir(scratch).unwrap().count(), 0);
}

#[tokio::test]
async fn pptx_needs_a_deck_and_renderer_errors_are_clear() {
    let h = harness();
    let id = h.project("page");
    h.file(&id, "page.html", "<h1>not a deck</h1>");
    let r = h
        .post(
            &format!("/api/projects/{id}/export/pptx"),
            json!({ "fileName": "page.html" }),
        )
        .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        r.json()["error"]["message"]
            .as_str()
            .unwrap()
            .contains("not a slide deck")
    );
    // A page renders as a full-page image.
    let r = h
        .post(
            &format!("/api/projects/{id}/export/image"),
            json!({ "fileName": "page.html" }),
        )
        .await;
    assert_eq!(png_size(&r.body), Some((1920, 2_000)));
    // WebP for a page; other formats are refused.
    let r = h
        .post(
            &format!("/api/projects/{id}/export/image"),
            json!({ "fileName": "page.html", "imageFormat": "webp" }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.header(header::CONTENT_TYPE), "image/webp");
    assert!(r.header(header::CONTENT_DISPOSITION).contains("page.webp"));
    let r = h
        .post(
            &format!("/api/projects/{id}/export/image"),
            json!({ "fileName": "page.html", "imageFormat": "gif" }),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);

    let h = harness_with(Fake {
        unavailable: true,
        ..Fake::default()
    });
    let id = deck_project(&h);
    let r = h
        .post(
            &format!("/api/projects/{id}/export/pdf-image"),
            json!({ "fileName": "index.html" }),
        )
        .await;
    assert_eq!(r.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(r.json()["error"]["code"], "UPSTREAM_UNAVAILABLE");
    assert!(
        r.json()["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Chrome")
    );
}

#[tokio::test]
async fn active_context_round_trip() {
    let h = harness();
    let id = h.project("Landing");
    assert_eq!(
        h.get("/api/active").await.json(),
        json!({ "active": false })
    );

    let r = h
        .post(
            "/api/active",
            json!({ "projectId": id, "fileName": "index.html" }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json()["active"], true);
    let got = h.get("/api/active").await.json();
    assert_eq!(got["projectId"], id.as_str());
    assert_eq!(got["projectName"], "Landing");
    assert_eq!(got["fileName"], "index.html");
    assert!(got["ageMs"].as_i64().unwrap() >= 0);

    assert_eq!(
        h.post("/api/active", json!({ "fileName": "x" }))
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        h.post("/api/active", json!({ "active": false }))
            .await
            .json(),
        json!({ "active": false })
    );
    assert_eq!(
        h.get("/api/active").await.json(),
        json!({ "active": false })
    );
}

/// A long page's image says how it went in (#450): the fit header on every
/// page capture and page-sliced PDF that is not the page as is; never on a
/// deck's slides.
#[tokio::test]
async fn a_long_page_export_says_it_was_scaled_or_cut() {
    let h = harness();
    let id = h.project("long");
    for (name, height) in [("short", 2_000), ("long", 30_379), ("longest", 100_000)] {
        h.file(
            &id,
            &format!("{name}.html"),
            format!("<body data-page-height=\"{height}\"><h1>{name}</h1></body>"),
        );
    }
    let fit_of = |r: &Reply| {
        r.headers
            .get(od_contracts::page_fit::HEADER)
            .map(|v| v.to_str().unwrap().to_owned())
    };
    // (file, imageFormat, deck flag) -> header.
    let cases: [(&str, &str, Option<bool>, Option<&str>); 9] = [
        ("short", "png", None, None),
        ("short", "jpeg", Some(false), None),
        ("long", "png", None, Some("page=30379; scale=66")),
        ("long", "png", Some(false), Some("page=30379; scale=66")),
        (
            "long",
            "jpeg",
            None,
            Some("page=30379; scale=50; cut=16384"),
        ),
        (
            "long",
            "webp",
            Some(false),
            Some("page=30379; scale=50; cut=16384"),
        ),
        (
            "longest",
            "png",
            None,
            Some("page=100000; scale=50; cut=40000"),
        ),
        (
            "longest",
            "png",
            Some(false),
            Some("page=100000; scale=50; cut=40000"),
        ),
        (
            "longest",
            "jpeg",
            None,
            Some("page=100000; scale=50; cut=16384"),
        ),
    ];
    for (file, format, deck, want) in cases {
        let mut body = json!({ "fileName": format!("{file}.html"), "imageFormat": format });
        if let Some(d) = deck {
            body["deck"] = json!(d);
        }
        let r = h
            .post(&format!("/api/projects/{id}/export/image"), body)
            .await;
        assert_eq!(r.status, StatusCode::OK, "{file} {format}");
        assert_eq!(fit_of(&r).as_deref(), want, "{file} {format} {deck:?}");
    }
    // Page slices are at scale 1: only a cut is news.
    for (file, want) in [
        ("short", None),
        ("long", None),
        ("longest", Some("page=100000; scale=100; cut=40000")),
    ] {
        let r = h
            .post(
                &format!("/api/projects/{id}/export/pdf-image"),
                json!({ "fileName": format!("{file}.html") }),
            )
            .await;
        assert_eq!(r.status, StatusCode::OK, "{file}");
        assert_eq!(fit_of(&r).as_deref(), want, "pdf-image {file}");
    }
    // A deck's slides never carry it, whatever the page height says.
    let deck = DECK.replace("<body>", "<body data-page-height=\"100000\">");
    h.file(&id, "deck.html", deck);
    for body in [
        json!({ "fileName": "deck.html", "index": 1 }),
        json!({ "fileName": "deck.html" }),
    ] {
        let r = h
            .post(&format!("/api/projects/{id}/export/image"), body.clone())
            .await;
        assert_eq!(r.status, StatusCode::OK, "{body}");
        assert_eq!(fit_of(&r), None, "{body}");
    }
    let r = h
        .post(
            &format!("/api/projects/{id}/export/pdf-image"),
            json!({ "fileName": "deck.html" }),
        )
        .await;
    assert_eq!(fit_of(&r), None, "deck pdf-image");
}

/// An export of a page that was still adding content says so (#691), for
/// every still format; one of a page that stood still does not.
#[tokio::test]
async fn an_export_of_a_page_still_adding_content_says_so() {
    let h = harness();
    let id = h.project("feed");
    h.file(&id, "still.html", "<h1>Tea</h1>");
    h.file(&id, "feed.html", "<h1 data-late>Tea</h1>");
    h.file(&id, "still-deck.html", DECK);
    let deck = DECK.replace("<body>", "<body data-late>");
    h.file(&id, "feed-deck.html", deck);
    let page = [("still.html", false), ("feed.html", true)];
    let deck = [("still-deck.html", false), ("feed-deck.html", true)];
    for (kind, body, files) in [
        ("pdf", json!({}), page),
        ("pdf-image", json!({}), page),
        ("image", json!({}), page),
        (
            "image",
            json!({ "deck": false, "imageFormat": "jpeg" }),
            page,
        ),
        (
            "image",
            json!({ "deck": false, "imageFormat": "webp" }),
            page,
        ),
        ("pptx", json!({}), deck),
    ] {
        for (file, want) in files {
            let mut body = body.clone();
            body["fileName"] = json!(file);
            let r = h
                .post(&format!("/api/projects/{id}/export/{kind}"), body.clone())
                .await;
            assert_eq!(r.status, StatusCode::OK, "{kind} {body}");
            let said = r.headers.get(od_contracts::late_content::HEADER);
            let said = said.map(|v| v.to_str().unwrap());
            let is_late = od_contracts::late_content::is_late(said);
            assert_eq!(is_late, want, "{kind} {body}");
        }
    }
}

/// The image PPTX carries the deck's speaker notes (#440), read as the UI
/// reads them: `aside.notes` inside each `section.slide` here.
#[tokio::test]
async fn the_image_pptx_carries_the_decks_speaker_notes() {
    let h = harness();
    let id = h.project("noted");
    h.file(
        &id,
        "deck.html",
        r#"<!doctype html><body>
<section class="slide"><h1>One</h1><aside class="notes">Notes for slide one</aside></section>
<section class="slide"><h1>Two</h1><aside class="notes">Notes for slide <b>two</b> &amp; more</aside></section>
<section class="slide"><h1>Three</h1></section>
</body>"#,
    );
    let r = h
        .post(
            &format!("/api/projects/{id}/export/pptx"),
            json!({ "fileName": "deck.html" }),
        )
        .await;
    assert_eq!(
        r.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&r.body)
    );
    let names = zip_names(&r.body);
    let pages: Vec<&String> = names
        .iter()
        .filter(|n| n.starts_with("ppt/notesSlides/notesSlide"))
        .collect();
    assert_eq!(
        pages,
        [
            "ppt/notesSlides/notesSlide1.xml",
            "ppt/notesSlides/notesSlide2.xml"
        ]
    );
    let read = |name: &str| {
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(&r.body[..])).unwrap();
        let mut body = String::new();
        zip.by_name(name)
            .unwrap()
            .read_to_string(&mut body)
            .unwrap();
        body
    };
    assert!(read("ppt/notesSlides/notesSlide1.xml").contains("<a:t>Notes for slide one</a:t>"));
    assert!(
        read("ppt/notesSlides/notesSlide2.xml")
            .contains("<a:t>Notes for slide two &amp; more</a:t>")
    );
    assert!(read("ppt/slides/_rels/slide1.xml.rels").contains("notesSlide1.xml"));
    assert!(!read("ppt/slides/_rels/slide3.xml.rels").contains("notesSlide"));
}
