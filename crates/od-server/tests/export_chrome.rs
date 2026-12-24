//! Exports of a page whose scripts add project files (#661), through the
//! real routes and a real Chrome: the pictures show as in the preview, and
//! nothing outside the project ever does. Read by pixel.
//!
//! Needs Chrome like od-render-cdp's tests; `OD_SKIP_CHROME_TESTS=1` skips it.

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use crate::common;

use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::Pdf;
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings};
use od_contracts::CreateProjectRequest;
use od_export::image::{Rgb, decode_rgb, solid_png};
use od_server::AppState;
use serde_json::{Value, json};
use std::io::Read as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

const TEA: [u8; 3] = [20, 160, 60];
const BG: [u8; 3] = [30, 60, 220];
const CUP: [u8; 3] = [240, 170, 20];
/// Only files the export must not read are red.
const RED: [u8; 3] = [255, 0, 0];

struct Daemon {
    tmp: tempfile::TempDir,
    state: AppState,
    app: axum::Router,
}

/// `None`: no real-browser tests here.
fn daemon() -> Option<Daemon> {
    if std::env::var("OD_SKIP_CHROME_TESTS").as_deref() == Ok("1") {
        eprintln!("OD_SKIP_CHROME_TESTS=1: skipping browser exports");
        return None;
    }
    let chrome = od_render_cdp::find_chrome().expect("Chrome/Edge/Chromium is required");
    let tmp = tempfile::tempdir().unwrap();
    let mut state = common::state_in(tmp.path());
    let renderer = od_render_cdp::CdpRenderer::with_executable(&chrome);
    state.platform.renderer = if od_render_cdp::chrome_sandbox_works(&chrome) {
        renderer
    } else {
        renderer.without_chrome_sandbox()
    };
    let app = od_server::router(state.clone());
    Some(Daemon { tmp, state, app })
}

impl Daemon {
    fn project(&self) -> String {
        let (p, _) = self
            .state
            .store
            .create_project(CreateProjectRequest {
                name: "Menu".to_owned(),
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

    /// The project's folder on disk.
    fn dir(&self, project: &str) -> std::path::PathBuf {
        let project = self.state.store.get_project(project).unwrap();
        self.state.store.project_root(&project).unwrap().dir
    }

    async fn export(&self, project: &str, kind: &str, body: Value) -> Vec<u8> {
        let uri = format!("/api/projects/{project}/export/{kind}");
        let (status, bytes) = common::call(&self.app, "POST", &uri, Some(body)).await;
        assert!(
            status.is_success(),
            "{kind}: {status} {}",
            String::from_utf8_lossy(&bytes)
        );
        bytes
    }

    async fn quit(self) {
        self.state.platform.renderer.close_browsers().await;
    }
}

fn solid(rgb: [u8; 3]) -> Vec<u8> {
    solid_png(40, 40, rgb).unwrap()
}

/// How many pixels of `image` are `rgb`, give or take a colour conversion.
fn count(image: &Rgb, rgb: [u8; 3]) -> usize {
    image
        .pixels
        .as_chunks::<3>()
        .0
        .iter()
        .filter(|p| p.iter().zip(rgb).all(|(a, b)| a.abs_diff(b) <= 12))
        .count()
}

/// Every page of `pdf` drawn at one pixel per point.
fn pdf_pages(pdf: &[u8]) -> Vec<Rgb> {
    let pdf = Pdf::new(pdf.to_vec()).unwrap();
    let cache = RenderCache::new();
    let settings = PixmapSettings {
        x_scale: 1.0,
        y_scale: 1.0,
        bg_color: WHITE,
    };
    pdf.pages()
        .iter()
        .map(|page| {
            let map = hayro::render(
                page,
                &cache,
                &InterpreterSettings::default(),
                &RenderSettings::default(),
                &settings,
            );
            Rgb {
                width: u32::from(map.width()),
                height: u32::from(map.height()),
                pixels: map
                    .data_as_u8_slice()
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .flat_map(|p| [p[0], p[1], p[2]])
                    .collect(),
            }
        })
        .collect()
}

/// The issue's page, in a folder of its own: an image through `innerHTML`,
/// a background through `style.backgroundImage`, one image far below the
/// fold that loads lazily.
const PAGE: &str = r#"<!doctype html><html><head><style>
*{margin:0} body{width:600px}
#menu img{display:block;width:200px;height:200px} #hero{width:200px;height:200px}
#far{margin-top:4200px}
</style></head><body><div id="menu"></div><div id="hero"></div><div id="far"></div><script>
const items = [{ t: 'Tea', img: '../img/tea.png' }];
menu.innerHTML = items.map(i => `<img src="${i.img}">`).join('');
hero.style.backgroundImage = "url('../img/b%C3%A1n%20bg.png?v=2')";
far.innerHTML = '<img loading="lazy" style="width:200px;height:200px" src="../img/cup.png">';
</script></body></html>"#;

/// A project with [`PAGE`] and its pictures, and the request to export it.
fn menu(d: &Daemon) -> (String, Value) {
    let id = d.project();
    d.file(&id, "site/index.html", PAGE);
    d.file(&id, "img/tea.png", solid(TEA));
    std::fs::write(d.dir(&id).join("img/bán bg.png"), solid(BG)).unwrap();
    d.file(&id, "img/cup.png", solid(CUP));
    (id, json!({ "fileName": "site/index.html", "deck": false }))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_exports_the_pictures_its_scripts_add() {
    let Some(d) = daemon() else { return };
    let (id, file) = menu(&d);
    let png = d.export(&id, "image", file.clone()).await;
    let shot = decode_rgb(&png).unwrap();
    for (what, rgb) in [("innerHTML", TEA), ("background", BG), ("lazy", CUP)] {
        let n = count(&shot, rgb);
        assert!((39_000..=40_000).contains(&n), "PNG, {what}: {n} pixels");
    }
    for format in ["jpeg", "webp"] {
        let mut body = file.clone();
        body["imageFormat"] = json!(format);
        let with = d.export(&id, "image", body).await.len();
        assert!(with > 1_000, "{format}: {with} bytes");
    }
    d.quit().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_prints_the_pictures_its_scripts_add() {
    let Some(d) = daemon() else { return };
    let (id, file) = menu(&d);
    let pages = pdf_pages(&d.export(&id, "pdf", file).await);
    for (what, rgb) in [("innerHTML", TEA), ("background", BG), ("lazy", CUP)] {
        let n: usize = pages.iter().map(|p| count(p, rgb)).sum();
        // 200 CSS px are 150 points; a page break may cut one.
        assert!(n > 15_000, "PDF, {what}: {n} pixels");
    }
    d.quit().await;
}

/// The bundle drops the page's `<base href>`; what its scripts add is still
/// found from there, as in the preview. A link inside the project is
/// followed, and `#…` stays in the page.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_with_a_base_exports_the_pictures_its_scripts_add() {
    let Some(d) = daemon() else { return };
    let id = d.project();
    d.file(
        &id,
        "index.html",
        r##"<!doctype html><html><head><base href="assets/"><style>*{margin:0} img,svg{display:block;width:100px;height:100px}</style></head>
<body><div id="all"></div><svg><defs><linearGradient id="g"><stop stop-color="#f0aa14"/></linearGradient></defs><rect width="100" height="100" fill="url(#g)"/></svg>
<script>all.innerHTML = '<img src="tea.png"><img src="link.png">';</script></body></html>"##,
    );
    d.file(&id, "assets/tea.png", solid(TEA));
    d.file(&id, "real/bg.png", solid(BG));
    #[cfg(unix)]
    std::os::unix::fs::symlink("../real/bg.png", d.dir(&id).join("assets/link.png")).unwrap();
    #[cfg(not(unix))]
    d.file(&id, "assets/link.png", solid(BG));
    let body = json!({ "fileName": "index.html", "deck": false });
    let shot = decode_rgb(&d.export(&id, "image", body).await).unwrap();
    for (what, rgb) in [("base", TEA), ("link", BG), ("gradient", CUP)] {
        assert_eq!(count(&shot, rgb), 10_000, "{what}");
    }
    d.quit().await;
}

/// A deck draws its pictures slide by slide: a background shown first when
/// its slide is, in tabs beside the first one too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deck_exports_the_pictures_its_scripts_add() {
    let Some(d) = daemon() else { return };
    let id = d.project();
    let slides = r#"<section class="slide"></section>"#.repeat(8);
    d.file(
        &id,
        "deck.html",
        format!(
            r#"<!doctype html><html><head><style>
*{{margin:0}} .slide{{display:none;position:relative;width:1280px;height:720px;background:#fff}} .slide.active{{display:block}}
.pic{{position:absolute;left:0;top:0;width:400px;height:400px;background-size:cover}} img{{position:absolute;left:600px;top:0;width:400px;height:400px}}
</style></head><body>{slides}<script>
document.querySelectorAll('.slide').forEach((s, i) => {{
  s.classList.toggle('active', i === 0);
  s.innerHTML = '<div class="pic"></div><img src="img/tea.png">';
  s.firstChild.style.backgroundImage = `url(img/bg-${{i}}.png)`;
}});
</script></body></html>"#
        ),
    );
    d.file(&id, "img/tea.png", solid(TEA));
    let back = |i: usize| [30, 60, 100 + 20 * u8::try_from(i).unwrap()];
    for i in 0..8 {
        d.file(&id, &format!("img/bg-{i}.png"), solid(back(i)));
    }
    let file = json!({ "fileName": "deck.html" });
    // Tells one slide's blue from the next one's.
    let shows = |image: &Rgb, rgb: [u8; 3]| {
        image
            .pixels
            .as_chunks::<3>()
            .0
            .iter()
            .filter(|p| p.iter().zip(rgb).all(|(a, b)| a.abs_diff(b) <= 6))
            .count()
    };

    let pptx = d.export(&id, "pptx", file.clone()).await;
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(pptx)).unwrap();
    for i in 0..8 {
        let mut entry = zip
            .by_name(&format!("ppt/media/image{}.png", i + 1))
            .unwrap();
        let mut png = Vec::new();
        entry.read_to_end(&mut png).unwrap();
        let slide = decode_rgb(&png).unwrap();
        for (what, rgb) in [("background", back(i)), ("image", TEA)] {
            let n = shows(&slide, rgb);
            assert!(n > 150_000, "slide {}, {what}: {n} pixels", i + 1);
        }
    }

    let pages = pdf_pages(&d.export(&id, "pdf", file.clone()).await);
    assert_eq!(pages.len(), 8);
    for (i, page) in pages.iter().enumerate() {
        for (what, rgb) in [("background", back(i)), ("image", TEA)] {
            let n = shows(page, rgb);
            assert!(n > 40_000, "PDF page {}, {what}: {n} pixels", i + 1);
        }
    }

    // The editable PPTX takes each picture out of the page.
    let pptx = d.export(&id, "pptx-editable", file).await;
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(pptx)).unwrap();
    let mut colours = Vec::new();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).unwrap();
        if entry.name().unwrap().ends_with(".png") {
            let mut png = Vec::new();
            entry.read_to_end(&mut png).unwrap();
            let image = decode_rgb(&png).unwrap();
            colours.push([image.pixels[0], image.pixels[1], image.pixels[2]]);
        }
    }
    for i in 0..8 {
        assert!(colours.contains(&back(i)), "slide {}: {colours:?}", i + 1);
    }
    assert_eq!(colours.iter().filter(|c| **c == TEA).count(), 8);
    d.quit().await;
}

/// A page asks for red pictures everywhere but in its project; none shows,
/// in a PNG or a PDF, while its own file beside them does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_exports_nothing_from_outside_its_project() {
    let Some(d) = daemon() else { return };
    let (id, other) = (d.project(), d.project());
    d.file(&id, "img/tea.png", solid(TEA));
    d.file(&other, "img/red.png", solid(RED));
    let outside = d.tmp.path().join("outside");
    std::fs::create_dir_all(outside.join("folder")).unwrap();
    for name in ["red.png", "folder/red.png"] {
        std::fs::write(outside.join(name), solid(RED)).unwrap();
    }
    // App data: beside the project folders, in the data folder.
    let data = d.state.store.data_dir().root().to_path_buf();
    std::fs::write(data.join("red.png"), solid(RED)).unwrap();
    let here = d.dir(&id);
    // Hidden files, by name and through a link of the project's own.
    std::fs::create_dir_all(here.join(".secret")).unwrap();
    std::fs::write(here.join(".secret/red.png"), solid(RED)).unwrap();
    std::fs::write(here.join(".red.png"), solid(RED)).unwrap();
    let mut asked: Vec<String> = [
        ".red.png",
        ".secret/red.png",
        "img/../.red.png",
        "%2Ered.png",
        "../red.png",
        "../../red.png",
        "../../../red.png",
        "..%2F..%2Fred.png",
        "..%2F..%2F..%2Fred.png",
        "%2e%2e%2f%2e%2e%2fred.png",
        "..%5C..%5Cred.png",
    ]
    .map(str::to_owned)
    .to_vec();
    asked.push(format!("../{other}/img/red.png"));
    asked.push(format!("..%2F{other}%2Fimg%2Fred.png"));
    for file in [
        outside.join("red.png"),
        data.join("red.png"),
        d.dir(&other).join("img/red.png"),
        here.join(".red.png"),
    ] {
        let path = file.canonicalize().unwrap();
        let path = path.to_string_lossy().replace('\\', "/");
        asked.push(format!("file:///{}", path.trim_start_matches('/')));
        asked.push(format!("%2F{}", path.trim_start_matches('/')));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink(outside.join("red.png"), here.join("link.png")).unwrap();
        symlink(outside.join("folder"), here.join("linked")).unwrap();
        symlink(here.join(".red.png"), here.join("shown.png")).unwrap();
        asked.extend(["link.png", "linked/red.png", "shown.png"].map(str::to_owned));
    }
    // A server on this machine: it must not even hear from the page.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    let heard = Arc::clone(&hits);
    std::thread::spawn(move || {
        for conn in listener.incoming().flatten() {
            heard.fetch_add(1, Ordering::SeqCst);
            drop(conn);
        }
    });
    for host in ["127.0.0.1", "localhost"] {
        asked.push(format!("http://{host}:{port}/red.png"));
    }
    d.file(
        &id,
        "index.html",
        format!(
            r#"<!doctype html><style>*{{margin:0}} img,i{{display:inline-block;width:40px;height:40px;background-size:cover}}</style>
<div id="all"></div><script>
for (const url of {}) {{
  const img = new Image(); img.src = url; all.append(img);
  const box = document.createElement('i'); box.style.backgroundImage = `url("${{url}}")`; all.append(box);
}}
const own = new Image(); own.src = 'img/tea.png'; all.append(own);
</script>"#,
            json!(asked)
        ),
    );

    let file = json!({ "fileName": "index.html", "deck": false });
    let shot = decode_rgb(&d.export(&id, "image", file.clone()).await).unwrap();
    assert_eq!(count(&shot, RED), 0, "PNG");
    assert!(count(&shot, TEA) >= 1_500, "the page's own file is missing");
    let pages = pdf_pages(&d.export(&id, "pdf", file).await);
    assert_eq!(pages.iter().map(|p| count(p, RED)).sum::<usize>(), 0, "PDF");
    assert!(pages.iter().map(|p| count(p, TEA)).sum::<usize>() >= 800);

    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert_eq!(hits.load(Ordering::SeqCst), 0, "the page reached {port}");
    d.quit().await;
}

/// #693: a still export names what the page uses and the project does not
/// have: in its HTML and CSS, and what a script asks for as it renders. A
/// file that is there and is not given to a script is not said to be missing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_still_export_names_what_the_project_does_not_have() {
    use tower::ServiceExt as _;
    let Some(d) = daemon() else { return };
    let id = d.project();
    d.file(&id, "img/tea.png", solid(TEA));
    std::fs::write(d.dir(&id).join("img/.hidden.png"), solid(RED)).unwrap();
    d.file(
        &id,
        "site/index.html",
        r#"<!doctype html><style>#two{background:url(../img/bg.png)}</style>
<section class="slide" id="one"><h1>Tea</h1><img src="../img/gone.png"></section>
<section class="slide" id="two"></section>
<script>for (const src of ['../img/late.png', '../img/tea.png', '../img/.hidden.png'])
  one.append(Object.assign(new Image(), { src }));</script>"#,
    );
    for (kind, format) in [
        ("image", "png"),
        ("image", "jpeg"),
        ("image", "webp"),
        ("pdf", ""),
        ("pdf-image", ""),
        ("pptx", ""),
        ("pptx-editable", ""),
    ] {
        let mut body = json!({ "fileName": "site/index.html" });
        if kind == "image" {
            body["imageFormat"] = json!(format);
        }
        let req = axum::http::Request::post(format!("/api/projects/{id}/export/{kind}"))
            .header("content-type", "application/json")
            .body(axum::body::Body::from(body.to_string()))
            .unwrap();
        let res = d.app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), 200, "{kind} {format}");
        assert_eq!(
            res.headers()[od_contracts::missing_files::ABSENT_HEADER],
            "total=3; files=img/bg.png,img/gone.png,img/late.png",
            "{kind} {format}"
        );
    }
    d.quit().await;
}

/// A film whose page needs a project file over the limit, or one that cannot
/// be read, fails with the file's name, the reason and what to do, whether
/// the page has the file in its HTML or a script adds it. One that is not
/// there, or that the project does not give, stays out as before. A still
/// export keeps its words. The UI words the failure in its own language from
/// the code and `params`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_film_names_the_file_it_cannot_have() {
    let Some(d) = daemon() else { return };
    let id = d.project();
    d.file(&id, "img/tea.png", solid(TEA));
    std::fs::File::create(d.dir(&id).join("img/big.png"))
        .unwrap()
        .set_len(od_export::standalone::MAX_ASSET_BYTES + 1)
        .unwrap();
    let mut cases = vec![(
        "big.png",
        "is over the 50 MiB limit",
        "FILM_FILE_TOO_LARGE",
        json!({ "name": "img/big.png", "maxMb": "50" }),
    )];
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let locked = d.dir(&id).join("img/locked.png");
        std::fs::write(&locked, solid(RED)).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        // Root reads every file.
        if std::fs::read(&locked).is_err() {
            cases.push((
                "locked.png",
                "could not be read",
                "FILM_FILE_UNREADABLE",
                json!({ "name": "img/locked.png" }),
            ));
        }
    }
    let film = |body: &str| {
        d.file(
            &id,
            "film/index.html",
            format!(
                r#"<!doctype html><div data-composition-id="main" data-width="320" data-height="180" data-duration="1" data-fps="5" id="pic"></div>
{body}<script>window.__timelines = {{ main: {{ duration: () => 1, pause() {{}}, seek() {{}} }} }};</script>"#
            ),
        );
    };
    let export = |kind: &'static str, body: Value| {
        let uri = format!("/api/projects/{id}/export/{kind}");
        let app = &d.app;
        async move { common::call(app, "POST", &uri, Some(body)).await }
    };
    let mp4 = json!({ "fileName": "film/index.html" });

    let mut wrong = Vec::new();
    for (name, why, code, params) in cases {
        for place in [
            r#"<img src="../img/FILE">"#,
            "<style>#pic{background:url(../img/FILE)}</style>",
            r#"<script>pic.innerHTML = '<img src="../img/FILE">';</script>"#,
            "<script>pic.style.backgroundImage = 'url(../img/FILE)';</script>",
        ] {
            film(&place.replace("FILE", name));
            let (status, body) = export("mp4", mp4.clone()).await;
            let error = serde_json::from_slice::<Value>(&body).unwrap_or_default();
            let said = error["error"]["message"].as_str().unwrap_or_default();
            if status != 502
                || error["error"]["code"] != code
                || error["error"]["params"] != params
                || !said.contains(&format!("img/{name} {why}"))
                || !said.contains("export again")
            {
                wrong.push(format!("{name}, {place}: {status} {error}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");

    // The PNG of a page with the same file says what it said.
    film(r#"<img src="../img/big.png">"#);
    let (status, body) = export("image", mp4.clone()).await;
    let error = serde_json::from_slice::<Value>(&body).unwrap();
    assert_eq!(status, 413, "{error}");
    let words = "assetBytes 52428801 exceeds the limit of 52428800";
    assert_eq!(error["error"]["message"], words);
    assert_eq!(error["error"]["code"], "FILE_TOO_LARGE");
    let params = json!({ "name": "img/big.png", "maxMb": "50" });
    assert_eq!(error["error"]["params"], params);

    // A link out of the project is refused, in the words it had.
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(d.tmp.path(), d.dir(&id).join("out")).unwrap();
        film(r#"<img src="../out/red.png">"#);
        let (status, body) = export("mp4", mp4.clone()).await;
        let said = String::from_utf8_lossy(&body);
        assert_eq!(status, 500, "{said}");
        assert!(!said.contains("could not be read"), "{said}");
    }

    std::fs::write(d.dir(&id).join("img/.hidden.png"), solid(RED)).unwrap();
    film(
        r#"<img src="../img/gone.png"><script>for (const src of ['../img/gone.png', '../img/.hidden.png', '../../../red.png', '../img/tea.png']) pic.append(Object.assign(new Image(), { src }));</script>"#,
    );
    let (status, body) = export("mp4", mp4).await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    d.quit().await;
}

/// A film whose page waits for a picture that never gets there says how long
/// it waited, with a code and the seconds for the UI to word.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_film_says_how_long_it_waited_for_a_file() {
    let Some(d) = daemon() else { return };
    let id = d.project();
    d.file(&id, "img/tea.png", solid(TEA));
    d.file(
        &id,
        "index.html",
        r#"<!doctype html><div data-composition-id="main" data-width="320" data-height="180" data-duration="1" data-fps="5" id="pic"></div>
<script>HTMLImageElement.prototype.decode = () => new Promise(() => {});
pic.innerHTML = '<img src="img/tea.png">';
window.__timelines = { main: { duration: () => 1, pause() {}, seek() {} } };</script>"#,
    );
    let mut state = d.state.clone();
    let renderer = d.state.platform.renderer.clone();
    state.platform.renderer = renderer.with_step_timeout(std::time::Duration::from_secs(4));
    let app = od_server::router(state);
    let uri = format!("/api/projects/{id}/export/mp4");
    let body = json!({ "fileName": "index.html" });
    let (status, body) = common::call(&app, "POST", &uri, Some(body)).await;
    let error = &serde_json::from_slice::<Value>(&body).unwrap()["error"];
    assert_eq!(status, 502, "{error}");
    assert_eq!(error["code"], "FILM_FILE_LATE", "{error}");
    assert_eq!(error["params"], json!({ "seconds": "3" }));
    let words = "render failed: the page waited 3 s for a file that did not load";
    let said = error["message"].as_str().unwrap();
    assert!(said.starts_with(words), "{said}");
    d.quit().await;
}
