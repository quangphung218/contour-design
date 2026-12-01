//! Track W2-media routes through the real handlers: HyperFrames MP4 (fake
//! frame renderer, real ffmpeg), live artifacts, plugins, media
//! generation against a loopback fake provider.

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use futures_util::future::BoxFuture;
use http_body_util::BodyExt;
use od_content::{ContentRoots, ContentStore};
use od_contracts::CreateProjectRequest;
use od_export::hyperframes::frame_count;
use od_export::image::solid_png;
use od_export::renderer::frame_file_name;
use od_export::{
    CaptureOptions, DeckMode, FrameOptions, FrameSet, RenderError, RenderResult, RenderTarget,
    Renderer, Slides,
};
use od_server::routes::media::{Deps, routes_with};
use od_server::{AppState, ServerConfig};
use od_store::{DataDir, Store};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

/// Writes solid frames whose red channel encodes the frame time; records
/// the options and target size it was called with.
#[derive(Default)]
struct Frames {
    seen: Mutex<Vec<(FrameOptions, u32, u32)>>,
    /// Runs once during the next capture (a file changed mid-render).
    during: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl Renderer for Frames {
    fn render_slides<'a>(
        &'a self,
        _: &'a RenderTarget,
        _: DeckMode,
    ) -> BoxFuture<'a, RenderResult<Slides>> {
        Box::pin(async { Err(RenderError::Unsupported("slides")) })
    }
    fn render_frames<'a>(
        &'a self,
        target: &'a RenderTarget,
        options: FrameOptions,
        out_dir: &'a Path,
    ) -> BoxFuture<'a, RenderResult<FrameSet>> {
        Box::pin(async move {
            self.seen
                .lock()
                .unwrap()
                .push((options, target.width, target.height));
            let during = self.during.lock().unwrap().take();
            if let Some(during) = during {
                during();
            }
            let count = u32::try_from(frame_count(options.duration_ms, options.fps)).unwrap();
            std::fs::create_dir_all(out_dir).unwrap();
            for i in 0..count {
                let png = solid_png(
                    target.width,
                    target.height,
                    [u8::try_from(i * 4).unwrap(), 0, 0],
                )
                .unwrap();
                std::fs::write(out_dir.join(frame_file_name(i)), png).unwrap();
            }
            Ok(FrameSet {
                count,
                fps: options.fps,
                width: target.width,
                height: target.height,
            })
        })
    }
    fn print_pdf<'a>(
        &'a self,
        _: &'a RenderTarget,
        _: DeckMode,
    ) -> BoxFuture<'a, RenderResult<Vec<u8>>> {
        Box::pin(async { Err(RenderError::Unsupported("pdf")) })
    }
    fn capture_page<'a>(
        &'a self,
        _: &'a RenderTarget,
        _: CaptureOptions,
    ) -> BoxFuture<'a, RenderResult<Vec<u8>>> {
        Box::pin(async { Err(RenderError::Unsupported("capture")) })
    }
}

pub struct Harness {
    pub tmp: tempfile::TempDir,
    pub state: AppState,
    frames: Arc<Frames>,
    app: Router,
}

fn content_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content")
}

fn harness() -> Harness {
    // Never pick up a real key from the machine running the tests.
    harness_env(Arc::new(|_: &str| None))
}

fn harness_env(env: Arc<od_media::config::EnvLookup>) -> Harness {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let content = content_root();
    let state = AppState {
        store: Arc::new(Store::open(DataDir::new(&data)).unwrap()),
        content: Arc::new(ContentStore::load(ContentRoots::bundled(&content))),
        config: Arc::new(ServerConfig {
            host: "127.0.0.1".to_owned(),
            ports: vec![7456],
            api_token: None,
            allowed_origins: Vec::new(),
            resource_root: content,
            daemon_url: None,
            mcp_daemon_url: true,
        }),
        runs: Arc::new(od_server::RunContext::new(
            Arc::new(od_runs::Runs::new(data.join("runs"))),
            od_runtime::EngineConfig::from_env(),
        )),
        preview: od_server::Preview::default(),
        platform: od_server::Platform::from_env(),
    };
    let frames = Arc::new(Frames::default());
    let deps = Deps {
        renderer: Arc::clone(&frames) as Arc<dyn Renderer>,
        env,
        limits: od_media::Limits {
            fal_poll_interval: std::time::Duration::from_millis(10),
            fal_max_poll: std::time::Duration::from_secs(5),
            ..od_media::Limits::default()
        },
    };
    let app = routes_with(deps).with_state(state.clone());
    Harness {
        tmp,
        state,
        frames,
        app,
    }
}

pub struct Reply {
    pub status: StatusCode,
    pub headers: axum::http::HeaderMap,
    pub body: Vec<u8>,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|_| panic!("json: {}", String::from_utf8_lossy(&self.body)))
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

    fn project_dir(&self, project: &str) -> PathBuf {
        let p = self.state.store.get_project(project).unwrap();
        self.state.store.project_root(&p).unwrap().dir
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
        self.post_with(uri, body, None).await
    }

    async fn post_with(&self, uri: &str, body: Value, bearer: Option<&str>) -> Reply {
        let mut req = Request::post(uri).header(header::CONTENT_TYPE, "application/json");
        if let Some(t) = bearer {
            req = req.header(header::AUTHORIZATION, format!("Bearer {t}"));
        }
        self.send(req.body(Body::from(body.to_string())).unwrap())
            .await
    }

    async fn put(&self, uri: &str, body: Value) -> Reply {
        self.send(
            Request::put(uri)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
    }
}

// ---------------------------------------------------------------------------
// HyperFrames MP4

const COMPOSITION: &str = r#"<!doctype html><html><body>
<div data-composition-id="main" data-width="321" data-height="181" data-fps="30" data-start="0" data-duration="2"></div>
<script>window.__timelines = { main: { seek() {} } };</script></body></html>"#;

fn ffprobe(mp4: &Path) -> Value {
    let ffmpeg = od_render_cdp::ffmpeg::find_ffmpeg().expect("ffmpeg is required");
    let out = std::process::Command::new(ffmpeg.with_file_name("ffprobe"))
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-count_frames",
            "-show_entries",
            "stream=codec_name,pix_fmt,width,height,nb_read_frames",
            "-of",
            "json",
        ])
        .arg(mp4)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice::<Value>(&out.stdout).unwrap()["streams"][0].clone()
}

#[tokio::test]
async fn mp4_export_encodes_the_composition() {
    let h = harness();
    let id = h.project("Motion");
    h.file(&id, "comp/index.html", COMPOSITION);

    let res = h
        .post(
            &format!("/api/projects/{id}/export/mp4"),
            json!({ "fileName": "comp/index.html", "title": "Promo" }),
        )
        .await;
    assert_eq!(
        res.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&res.body)
    );
    assert_eq!(res.headers[header::CONTENT_TYPE], "video/mp4");
    assert!(
        res.headers[header::CONTENT_DISPOSITION]
            .to_str()
            .unwrap()
            .contains("Promo.mp4")
    );
    assert_eq!(res.headers["x-od-audio-tracks"], "0");
    let seen = h.frames.seen.lock().unwrap().clone();
    assert_eq!(
        seen,
        vec![(
            FrameOptions {
                fps: 30,
                duration_ms: 2000,
                require_timeline: false,
            },
            321,
            181
        )]
    );
    let mp4 = h.tmp.path().join("a.mp4");
    std::fs::write(&mp4, &res.body).unwrap();
    let s = ffprobe(&mp4);
    assert_eq!(s["codec_name"], "h264", "{s}");
    assert_eq!(s["pix_fmt"], "yuv420p", "{s}");
    assert_eq!(s["nb_read_frames"], "60", "{s}");
    assert_eq!(
        (s["width"].as_u64(), s["height"].as_u64()),
        (Some(322), Some(182))
    );

    // Saved into the project instead of downloaded.
    let res = h
        .post(
            &format!("/api/projects/{id}/export/mp4"),
            json!({ "fileName": "comp/index.html", "output": "renders/promo.mp4", "fps": 15 }),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);
    let v = res.json();
    assert_eq!(v["file"]["name"], "renders/promo.mp4");
    assert_eq!(v["frames"], 30);
    let saved = h.project_dir(&id).join("renders/promo.mp4");
    assert_eq!(ffprobe(&saved)["nb_read_frames"], "30");
    // No scratch folders left behind.
    let scratch = h.state.store.data_dir().root().join("export-render");
    assert_eq!(std::fs::read_dir(scratch).unwrap().count(), 0);
}

/// PO 28/11: Export ▸ MP4 on a Motion film's tab. The film named is
/// rendered from its composition; the film already in the project is
/// handed over while it is certain to match, and rendered again once the
/// source, the fps or the film itself changed.
#[tokio::test]
async fn an_mp4_export_hands_over_the_film_rendered_from_the_same_source() {
    let h = harness();
    let id = h.project("Motion");
    h.file(&id, "comp/index.html", COMPOSITION);
    let renders = || h.frames.seen.lock().unwrap().len();
    let res = h
        .post(
            &format!("/api/projects/{id}/export/mp4"),
            json!({ "fileName": "comp/index.html", "output": "film.mp4" }),
        )
        .await;
    assert_eq!(
        res.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&res.body)
    );
    assert_eq!(renders(), 1);
    let film = std::fs::read(h.project_dir(&id).join("film.mp4")).unwrap();

    // The menu finds the film's composition.
    let res = h
        .get(&format!(
            "/api/projects/{id}/export/mp4-source?file=film.mp4"
        ))
        .await;
    assert_eq!(res.json()["fileName"], "comp/index.html");

    // Export of the film: the same bytes, no capture.
    let uri = format!("/api/projects/{id}/export/mp4");
    let export = |file: &'static str| h.post(&uri, json!({ "fileName": file, "title": "Film" }));
    let res = export("film.mp4").await;
    assert_eq!(
        res.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&res.body)
    );
    assert_eq!(res.headers["x-od-mp4-reused"], "1");
    assert_eq!(res.headers["x-od-audio-tracks"], "0");
    assert!(
        res.headers[header::CONTENT_DISPOSITION]
            .to_str()
            .unwrap()
            .contains("Film.mp4")
    );
    assert_eq!(res.body, film);
    assert_eq!(renders(), 1, "no new capture");
    // Named by its composition, too.
    assert_eq!(
        export("comp/index.html").await.headers["x-od-mp4-reused"],
        "1"
    );
    assert_eq!(renders(), 1);

    // Another fps is another film.
    let res = h
        .post(
            &format!("/api/projects/{id}/export/mp4"),
            json!({ "fileName": "film.mp4", "fps": 15 }),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(res.headers.get("x-od-mp4-reused").is_none());
    assert_eq!(renders(), 2);

    // Another video put at the film's path (an upload): no film of the
    // composition any more, so not offered and not rendered under its name.
    h.file(&id, "film.mp4", b"not the film");
    let res = h
        .get(&format!(
            "/api/projects/{id}/export/mp4-source?file=film.mp4"
        ))
        .await;
    assert_eq!(res.json()["fileName"], Value::Null);
    let res = export("film.mp4").await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(renders(), 2);
    h.file(&id, "film.mp4", &film);
    assert_eq!(export("film.mp4").await.headers["x-od-mp4-reused"], "1");
    assert_eq!(renders(), 2);

    // The source edited since: rendered again.
    h.file(
        &id,
        "comp/index.html",
        COMPOSITION.replace("<body>", "<body><p>new</p>"),
    );
    let res = export("film.mp4").await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(res.headers.get("x-od-mp4-reused").is_none());
    assert_eq!(renders(), 3);
}

/// Perf 01/12: a second download of the same source is the film
/// downloaded before (22.5 s → a file read). Any asset the page uses
/// changed renders again; put back, the film of those bytes comes back.
#[tokio::test]
async fn a_second_download_of_the_same_source_is_the_film_kept() {
    let h = harness();
    let id = h.project("Motion");
    h.file(&id, "comp/assets/logo.svg", "<svg xmlns=\"http://www.w3.org/2000/svg\"><rect width=\"4\" height=\"4\" fill=\"red\"/></svg>");
    h.file(
        &id,
        "comp/index.html",
        COMPOSITION.replace("<body>", r#"<body><img src="assets/logo.svg">"#),
    );
    let renders = || h.frames.seen.lock().unwrap().len();
    let uri = format!("/api/projects/{id}/export/mp4");
    let download = || h.post(&uri, json!({ "fileName": "comp/index.html" }));
    let first = download().await;
    assert_eq!(
        first.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&first.body)
    );
    assert!(first.headers.get("x-od-mp4-reused").is_none());
    assert_eq!(renders(), 1);

    let again = download().await;
    assert_eq!(again.status, StatusCode::OK);
    assert_eq!(again.headers["x-od-mp4-reused"], "cache");
    assert_eq!(again.headers["x-od-audio-tracks"], "0");
    assert_eq!(again.body, first.body, "the same film");
    assert_eq!(renders(), 1, "no new capture");

    // An image the page uses changed: rendered again.
    let logo = h.project_dir(&id).join("comp/assets/logo.svg");
    let red = std::fs::read(&logo).unwrap();
    std::fs::write(
        &logo,
        String::from_utf8(red.clone())
            .unwrap()
            .replace("red", "blue"),
    )
    .unwrap();
    let res = download().await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(
        res.headers.get("x-od-mp4-reused").is_none(),
        "an asset changed: rendered"
    );
    assert_eq!(renders(), 2);
    assert_eq!(download().await.headers["x-od-mp4-reused"], "cache");
    assert_eq!(renders(), 2);
    // Put back: the film of those bytes again.
    std::fs::write(&logo, &red).unwrap();
    let res = download().await;
    assert_eq!(res.headers["x-od-mp4-reused"], "cache");
    assert_eq!(res.body, first.body);
    // Another fps is another film.
    let res = h
        .post(&uri, json!({ "fileName": "comp/index.html", "fps": 15 }))
        .await;
    assert!(res.headers.get("x-od-mp4-reused").is_none());
    assert_eq!(renders(), 3);
    // Saved into the project: a file written, never the cache's bytes.
    let res = h
        .post(
            &uri,
            json!({ "fileName": "comp/index.html", "output": "film.mp4" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(renders(), 4);
}

/// A download whose sound changed during its render is not kept: what was
/// mixed is not known.
#[tokio::test]
async fn a_download_whose_sound_changed_during_its_render_is_not_kept() {
    let h = harness();
    let id = h.project("Motion");
    h.file(&id, "comp/assets/music.wav", wav(3));
    h.file(
        &id,
        "comp/index.html",
        COMPOSITION.replace(
            "</body>",
            r#"<audio src="assets/music.wav" data-volume="0.5"></audio></body>"#,
        ),
    );
    let uri = format!("/api/projects/{id}/export/mp4");
    let track = h.project_dir(&id).join("comp/assets/music.wav");
    let swapped = track.clone();
    *h.frames.during.lock().unwrap() =
        Some(Box::new(move || std::fs::write(&swapped, wav(2)).unwrap()));
    let res = h.post(&uri, json!({ "fileName": "comp/index.html" })).await;
    assert_eq!(
        res.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&res.body)
    );
    std::fs::write(&track, wav(3)).unwrap();
    let res = h.post(&uri, json!({ "fileName": "comp/index.html" })).await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(
        res.headers.get("x-od-mp4-reused").is_none(),
        "a film of unknown sound handed over"
    );
    assert_eq!(h.frames.seen.lock().unwrap().len(), 2);
    // That one was certain: kept.
    let res = h.post(&uri, json!({ "fileName": "comp/index.html" })).await;
    assert_eq!(res.headers["x-od-mp4-reused"], "cache");
    assert_eq!(h.frames.seen.lock().unwrap().len(), 2);
}

/// A track changed while the film was made: what was mixed is not known,
/// so the film is never handed over, even once the track is back.
#[tokio::test]
async fn a_film_whose_sound_changed_during_its_render_is_not_reused() {
    let h = harness();
    let id = h.project("Motion");
    h.file(&id, "comp/assets/music.wav", wav(3));
    let with_audio = COMPOSITION.replace(
        "</body>",
        r#"<audio src="assets/music.wav" data-volume="0.5"></audio></body>"#,
    );
    h.file(&id, "comp/index.html", &with_audio);
    let uri = format!("/api/projects/{id}/export/mp4");
    // Unchanged sound: the film is handed over.
    let res = h
        .post(
            &uri,
            json!({ "fileName": "comp/index.html", "output": "film.mp4" }),
        )
        .await;
    assert_eq!(
        res.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&res.body)
    );
    assert_eq!(
        h.post(&uri, json!({ "fileName": "film.mp4" }))
            .await
            .headers["x-od-mp4-reused"],
        "1"
    );
    // Changed mid-render, then put back.
    let track = h.project_dir(&id).join("comp/assets/music.wav");
    let swapped = track.clone();
    *h.frames.during.lock().unwrap() =
        Some(Box::new(move || std::fs::write(&swapped, wav(2)).unwrap()));
    let res = h
        .post(
            &uri,
            json!({ "fileName": "comp/index.html", "output": "film.mp4" }),
        )
        .await;
    assert_eq!(
        res.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&res.body)
    );
    std::fs::write(&track, wav(3)).unwrap();
    let before = h.frames.seen.lock().unwrap().len();
    let res = h.post(&uri, json!({ "fileName": "film.mp4" })).await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(
        res.headers.get("x-od-mp4-reused").is_none(),
        "a film of unknown sound handed over"
    );
    assert_eq!(h.frames.seen.lock().unwrap().len(), before + 1);
}

/// The page a film was rendered from is gone: the film's export renders
/// the project's composition now, not a missing file.
#[tokio::test]
async fn a_film_whose_source_is_gone_renders_the_projects_composition() {
    let h = harness();
    let id = h.project("Motion");
    h.file(&id, "old/index.html", COMPOSITION);
    let uri = format!("/api/projects/{id}/export/mp4");
    let res = h
        .post(
            &uri,
            json!({ "fileName": "old/index.html", "output": "film.mp4" }),
        )
        .await;
    assert_eq!(
        res.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&res.body)
    );
    h.file(&id, "new/index.html", COMPOSITION);
    h.state.store.delete_file(&id, "old/index.html").unwrap();
    let res = h
        .get(&format!(
            "/api/projects/{id}/export/mp4-source?file=film.mp4"
        ))
        .await;
    assert_eq!(res.json()["fileName"], "new/index.html");
    let res = h.post(&uri, json!({ "fileName": "film.mp4" })).await;
    assert_eq!(
        res.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&res.body)
    );
}

/// Reviewer 29/11: a clip the user uploaded beside a composition (or a
/// reference video the agent saved) is not a film of it. Its tab offers no
/// "MP4 video", and an export naming it renders nothing.
#[tokio::test]
async fn a_clip_beside_a_composition_is_no_film_of_it() {
    let h = harness();
    let id = h.project("Motion");
    h.file(&id, "comp/index.html", COMPOSITION);
    h.file(&id, "comp/assets/clip.mp4", b"the user's clip");
    h.file(&id, "reference/brand/intro.mp4", b"a reference video");
    for clip in ["comp/assets/clip.mp4", "reference/brand/intro.mp4"] {
        let res = h
            .get(&format!("/api/projects/{id}/export/mp4-source?file={clip}"))
            .await;
        assert_eq!(res.json()["fileName"], Value::Null, "{clip}");
        let res = h
            .post(
                &format!("/api/projects/{id}/export/mp4"),
                json!({ "fileName": clip }),
            )
            .await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{clip}");
        assert!(String::from_utf8_lossy(&res.body).contains(clip));
    }
    assert_eq!(h.frames.seen.lock().unwrap().len(), 0);
}

/// A Motion film rendered before the records (no record) is still the
/// project's film when it is the entry file Motion set.
#[tokio::test]
async fn the_entry_film_of_a_motion_project_is_offered_without_a_record() {
    let h = harness();
    let id = h.project("Motion");
    h.file(&id, "motion-source/film/index.html", COMPOSITION);
    h.file(&id, "film.mp4", b"an older render");
    let mut meta = h
        .state
        .store
        .get_project(&id)
        .unwrap()
        .metadata
        .unwrap_or_default();
    meta.entry_file = Some("film.mp4".into());
    h.state
        .store
        .update_project(
            &id,
            od_contracts::UpdateProjectRequest {
                metadata: Some(Some(meta)),
                ..od_contracts::UpdateProjectRequest::default()
            },
        )
        .unwrap();
    let res = h
        .get(&format!(
            "/api/projects/{id}/export/mp4-source?file=film.mp4"
        ))
        .await;
    assert_eq!(res.json()["fileName"], "motion-source/film/index.html");
    // No `fileName`: the entry film, so its composition.
    let res = h
        .post(&format!("/api/projects/{id}/export/mp4"), json!({}))
        .await;
    assert_eq!(
        res.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&res.body)
    );
    assert!(
        res.headers.get("x-od-mp4-reused").is_none(),
        "no record: rendered"
    );
    assert_eq!(h.frames.seen.lock().unwrap().len(), 1);
}

/// A film no composition renders is refused by name, and the menu is told
/// there is none.
#[tokio::test]
async fn an_mp4_with_no_composition_is_not_offered() {
    let h = harness();
    let id = h.project("Clips");
    h.file(&id, "clip.mp4", b"bytes");
    h.file(&id, "index.html", "<!doctype html><p>page</p>");
    let res = h
        .get(&format!(
            "/api/projects/{id}/export/mp4-source?file=clip.mp4"
        ))
        .await;
    assert_eq!(res.json()["fileName"], Value::Null);
    let res = h
        .post(
            &format!("/api/projects/{id}/export/mp4"),
            json!({ "fileName": "clip.mp4" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(String::from_utf8_lossy(&res.body).contains("clip.mp4"));
    assert_eq!(h.frames.seen.lock().unwrap().len(), 0);
}

/// A mono 16-bit 8 kHz WAV of `seconds` of a 440 Hz tone.
fn wav(seconds: u32) -> Vec<u8> {
    let n = seconds * 8_000;
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + 2 * n).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    for v in [1u16, 1] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for v in [8_000u32, 16_000] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for v in [2u16, 16] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(2 * n).to_le_bytes());
    for i in 0..n {
        let t = f64::from(i) / 8_000.0;
        #[allow(clippy::cast_possible_truncation)]
        let v = (12_000.0 * (2.0 * std::f64::consts::PI * 440.0 * t).sin()) as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

/// `codec_type:codec_name` of every stream of `mp4`.
fn streams(mp4: &Path) -> Vec<String> {
    let ffmpeg = od_render_cdp::ffmpeg::find_ffmpeg().expect("ffmpeg is required");
    let out = std::process::Command::new(ffmpeg.with_file_name("ffprobe"))
        .args([
            "-v",
            "error",
            "-show_entries",
            "stream=codec_type,codec_name",
            "-of",
            "csv=p=0",
        ])
        .arg(mp4)
        .output()
        .unwrap();
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|l| {
            let mut parts: Vec<&str> = l.split(',').collect();
            parts.sort_unstable();
            parts.join(":")
        })
        .collect()
}

#[tokio::test]
async fn mp4_export_mixes_the_composition_audio() {
    let h = harness();
    let id = h.project("Motion");
    h.file(&id, "comp/assets/music.wav", wav(3));
    let with_audio = COMPOSITION.replace(
        "</body>",
        r#"<audio src="assets/music.wav" data-volume="0.5"></audio></body>"#,
    );
    h.file(&id, "comp/index.html", &with_audio);
    let res = h
        .post(
            &format!("/api/projects/{id}/export/mp4"),
            json!({ "fileName": "comp/index.html", "output": "out.mp4" }),
        )
        .await;
    assert_eq!(
        res.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&res.body)
    );
    assert_eq!(res.json()["audioTracks"], 1);
    let mut got = streams(&h.project_dir(&id).join("out.mp4"));
    got.sort();
    assert_eq!(got, ["aac:audio", "h264:video"]);
    // A download says it in a header, for the Export toast and `od export`.
    let res = h
        .post(
            &format!("/api/projects/{id}/export/mp4"),
            json!({ "fileName": "comp/index.html" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.headers["x-od-audio-tracks"], "1");

    // Required sound with a missing file: refused before any capture.
    let required = with_audio
        .replace(
            "<body>",
            r#"<head><meta name="od-motion-audio" content="required"></head><body>"#,
        )
        .replace("assets/music.wav", "assets/gone.wav");
    h.file(&id, "comp/index.html", &required);
    let before = h.frames.seen.lock().unwrap().len();
    let res = h
        .post(
            &format!("/api/projects/{id}/export/mp4"),
            json!({ "fileName": "comp/index.html", "output": "out2.mp4" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    let msg = res.json()["error"]["message"].as_str().unwrap().to_owned();
    assert!(msg.contains("assets/gone.wav"), "{msg}");
    assert!(
        msg.contains(r#"content="silent"> to export without sound"#),
        "{msg}"
    );
    assert_eq!(h.frames.seen.lock().unwrap().len(), before, "no capture");
    assert!(!h.project_dir(&id).join("out2.mp4").exists());
}

#[tokio::test]
async fn mp4_export_rejects_non_compositions() {
    let h = harness();
    let id = h.project("Motion");
    h.file(&id, "plain.html", "<html><body>hi</body></html>");
    let res = h
        .post(
            &format!("/api/projects/{id}/export/mp4"),
            json!({ "fileName": "plain.html" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    // A plain page: the user reads that the project is no motion film,
    // under a code the UI words in their language.
    let err = &res.json()["error"];
    assert_eq!(err["code"], "NOT_A_COMPOSITION");
    let message = err["message"].as_str().unwrap();
    assert!(
        message.starts_with("This project is not a motion video: plain.html"),
        "{message}"
    );
    assert!(message.contains("data-composition-id"), "{message}");
    // A composition with a bad size is a motion film with a fault: its
    // own precise words.
    h.file(
        &id,
        "bad.html",
        r#"<div data-composition-id="m" data-width="0" data-height="5"></div>"#,
    );
    let res = h
        .post(
            &format!("/api/projects/{id}/export/mp4"),
            json!({ "fileName": "bad.html" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(res.json()["error"]["code"], "VALIDATION_FAILED");
    let res = h
        .post(
            &format!("/api/projects/{id}/export/mp4"),
            json!({ "fileName": "plain.html", "output": "x.mov" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert!(h.frames.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn motion_projects_lists_only_projects_with_a_composition() {
    let h = harness();
    let plain = h.project("Landing page");
    h.file(&plain, "index.html", "<html><body>hi</body></html>");
    // A sub-composition alone is not a film to render.
    h.file(&plain, "parts/intro.html", COMPOSITION);
    let top = h.project("HyperFrames");
    h.file(&top, "index.html", COMPOSITION);
    h.file(&top, "motion-source/film/index.html", COMPOSITION);
    // Motion keeps the film in a folder, with no top-level page.
    let motion = h.project("Motion");
    h.file(&motion, "motion-source/film/index.html", COMPOSITION);
    h.file(
        &motion,
        "motion-source/film/compositions/intro.html",
        COMPOSITION,
    );
    let _empty = h.project("Empty");

    let res = h.get("/api/media/motion-projects").await;
    assert_eq!(res.status, StatusCode::OK);
    let mut found: Vec<(String, String, String)> = res.json()["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            (
                p["id"].as_str().unwrap().to_owned(),
                p["name"].as_str().unwrap().to_owned(),
                p["fileName"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    found.sort();
    let mut want = vec![
        (
            top.clone(),
            "HyperFrames".to_owned(),
            "index.html".to_owned(),
        ),
        (
            motion.clone(),
            "Motion".to_owned(),
            "motion-source/film/index.html".to_owned(),
        ),
    ];
    want.sort();
    assert_eq!(found, want);

    // The agent rewrites the film as a plain page: no longer listed.
    h.file(
        &motion,
        "motion-source/film/index.html",
        "<p>not a film</p>",
    );
    let res = h.get("/api/media/motion-projects").await;
    let ids: Vec<Value> = res.json()["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].clone())
        .collect();
    assert_eq!(ids, [json!(top)]);
}

// ---------------------------------------------------------------------------
// Live artifacts

fn live_input() -> Value {
    json!({
        "title": "Sales board",
        "document": {
            "dataJson": { "total": 1 },
            "sourceJson": {
                "type": "daemon_tool",
                "toolName": "project_files.read_json",
                "input": { "path": "sales.json" },
                "outputMapping": { "dataPaths": [{ "from": "json.total", "to": "total" }] },
                "refreshPermission": "manual_refresh_granted_for_read_only"
            }
        }
    })
}

#[tokio::test]
async fn live_artifacts_over_http() {
    let h = harness();
    let id = h.project("Live");

    // <script> is refused before anything is stored.
    let res = h
        .post(
            "/api/tools/live-artifacts/create",
            json!({ "projectId": id, "input": live_input(), "templateHtml": "<p>{{data.total}}</p><script>alert(1)</script>" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        res.json()["error"]["message"]
            .as_str()
            .unwrap()
            .contains("script")
    );
    assert_eq!(
        h.get(&format!("/api/live-artifacts?projectId={id}"))
            .await
            .json()["artifacts"],
        json!([])
    );

    // A run's tool token decides the project and stamps the run id.
    let token = h
        .state
        .runs
        .tokens
        .issue("run-7", Some(&id), std::time::Duration::ZERO);
    let res = h
        .post_with(
            "/api/tools/live-artifacts/create",
            json!({ "input": live_input(), "templateHtml": "<p>Total: {{data.total}}</p>" }),
            Some(&token),
        )
        .await;
    assert_eq!(
        res.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&res.body)
    );
    let artifact = res.json()["artifact"].clone();
    let aid = artifact["id"].as_str().unwrap().to_owned();
    assert_eq!(artifact["createdByRunId"], "run-7");
    assert_eq!(artifact["projectId"], id.as_str());
    // A token for one project cannot name another.
    let res = h
        .post_with(
            "/api/tools/live-artifacts/create",
            json!({ "projectId": "other", "input": live_input() }),
            Some(&token),
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    let preview = h
        .get(&format!("/api/live-artifacts/{aid}/preview?projectId={id}"))
        .await;
    assert_eq!(preview.status, StatusCode::OK);
    assert_eq!(String::from_utf8_lossy(&preview.body), "<p>Total: 1</p>");
    // The template source, for the Studio's code view; unknown ids 404.
    let template = h
        .get(&format!(
            "/api/live-artifacts/{aid}/template?projectId={id}"
        ))
        .await;
    assert_eq!(template.status, StatusCode::OK);
    assert_eq!(
        String::from_utf8_lossy(&template.body),
        "<p>Total: {{data.total}}</p>"
    );
    let missing = h
        .get(&format!("/api/live-artifacts/nope/template?projectId={id}"))
        .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    let csp = preview.headers[header::CONTENT_SECURITY_POLICY]
        .to_str()
        .unwrap();
    // No scripts, and no loads off the daemon: `<img src="https://…?{{data}}">`
    // must not carry data out.
    for directive in [
        "sandbox;",
        "default-src 'none'",
        "img-src 'self' data: blob:",
        "script-src 'none'",
        "connect-src 'none'",
        "form-action 'none'",
        "base-uri 'none'",
    ] {
        assert!(csp.contains(directive), "{directive} in {csp}");
    }

    h.file(&id, "sales.json", r#"{"total": 1234}"#);
    let res = h
        .post(
            &format!("/api/live-artifacts/{aid}/refresh?projectId={id}"),
            json!({}),
        )
        .await;
    assert_eq!(
        res.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&res.body)
    );
    assert_eq!(res.json()["refresh"]["status"], "succeeded");
    let dir = h.project_dir(&id).join(".live-artifacts").join(&aid);
    let data: Value =
        serde_json::from_slice(&std::fs::read(dir.join("data.json")).unwrap()).unwrap();
    assert_eq!(data, json!({ "total": 1234 }));
    let preview = h
        .get(&format!("/api/live-artifacts/{aid}/preview?projectId={id}"))
        .await;
    assert_eq!(String::from_utf8_lossy(&preview.body), "<p>Total: 1234</p>");
    let log = h
        .get(&format!(
            "/api/live-artifacts/{aid}/refreshes?projectId={id}"
        ))
        .await
        .json();
    assert_eq!(log["refreshes"].as_array().unwrap().len(), 1);
    assert_eq!(
        std::fs::read_to_string(dir.join("refreshes.jsonl"))
            .unwrap()
            .lines()
            .count(),
        1
    );

    // Tool refresh + update through the agent family.
    let res = h
        .post_with(
            "/api/tools/live-artifacts/refresh",
            json!({ "artifactId": aid }),
            Some(&token),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);
    let res = h
        .post_with(
            "/api/tools/live-artifacts/update",
            json!({ "artifactId": aid, "input": { "title": "Sales" }, "templateHtml": "<iframe></iframe>" }),
            Some(&token),
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    let list = h
        .get(&format!("/api/tools/live-artifacts/list?projectId={id}"))
        .await
        .json();
    assert_eq!(list["artifacts"][0]["title"], "Sales board");
    assert_eq!(list["artifacts"][0]["refreshStatus"], "succeeded");
    // The file API still refuses the reserved folder.
    assert!(h.state.store.read_file(&id, ".live-artifacts/x").is_err());
}

// ---------------------------------------------------------------------------
// Plugins

#[tokio::test]
async fn bundled_plugins_list_info_and_apply() {
    let h = harness();
    let all = h.get("/api/plugins").await.json();
    let ids: Vec<&str> = all["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&"od-new-generation") && ids.contains(&"todo-write"));
    assert!(!ids.contains(&"od-default"), "hidden by default");
    let with_hidden = h
        .get("/api/plugins?includeHidden=1&kind=scenario")
        .await
        .json();
    let scenarios = with_hidden["plugins"].as_array().unwrap();
    assert_eq!(scenarios.len(), 10);
    assert!(scenarios.iter().all(|p| p["kind"] == "scenario"));

    let info = h.get("/api/plugins/od-media-generation").await;
    assert_eq!(info.status, StatusCode::OK);
    let info = info.json();
    assert!(info["plugin"]["body"].as_str().unwrap().len() > 100);
    assert_eq!(info["plugin"]["source"], "bundled");
    assert_eq!(
        h.get("/api/plugins/nope").await.status,
        StatusCode::NOT_FOUND
    );

    let res = h
        .post(
            "/api/plugins/od-new-generation/apply",
            json!({ "inputs": {} }),
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    let res = h
        .post(
            "/api/plugins/od-new-generation/apply",
            json!({ "inputs": { "artifactKind": "dashboard", "audience": "ops", "topic": "latency" }, "locale": "vi" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);
    let v = res.json();
    assert!(
        v["query"]
            .as_str()
            .unwrap()
            .starts_with("Generate a dashboard for ops on latency.")
    );
    assert_eq!(v["projectMetadata"]["taskKind"], "new-generation");
    let block = v["appliedPlugin"]["promptBlock"].as_str().unwrap();
    assert!(block.contains("## Plugin inputs") && block.contains("- **topic**: latency"));
}

// ---------------------------------------------------------------------------
// Media generation (loopback fake provider) and prompt templates

/// A fake OpenAI Images + ElevenLabs endpoint; records the auth header.
async fn fake_provider() -> (String, Arc<Mutex<Vec<String>>>) {
    use axum::routing::post;
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let s1 = Arc::clone(&seen);
    let s2 = Arc::clone(&seen);
    let app = Router::new()
        .route(
            "/v1/images/generations",
            post(move |h: axum::http::HeaderMap| async move {
                s1.lock().unwrap().push(h["authorization"].to_str().unwrap().to_owned());
                let png = solid_png(2, 2, [1, 2, 3]).unwrap();
                use base64::Engine;
                axum::Json(json!({ "data": [{ "b64_json": base64::engine::general_purpose::STANDARD.encode(png) }] }))
            }),
        )
        .route(
            "/v1/text-to-speech/{voice}",
            post(move |h: axum::http::HeaderMap| async move {
                s2.lock().unwrap().push(h["xi-api-key"].to_str().unwrap().to_owned());
                b"ID3fake".to_vec()
            }),
        );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (base, seen)
}

#[tokio::test]
async fn media_config_and_generation_write_into_the_project() {
    let h = harness();
    let id = h.project("Media");
    let (base, seen) = fake_provider().await;

    let cfg = h.get("/api/media/config").await.json();
    assert_eq!(cfg["providers"]["openai"]["configured"], false);
    let res = h
        .post(
            &format!("/api/projects/{id}/media/generate"),
            json!({ "surface": "image", "model": "gpt-image-1", "prompt": "a red square" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert!(
        res.json()["error"]["message"]
            .as_str()
            .unwrap()
            .contains("no openai API key")
    );
    assert!(seen.lock().unwrap().is_empty());

    let res = h
        .put(
            "/api/media/config",
            json!({ "providers": {
                "openai": { "apiKey": "sk-user-9876", "baseUrl": format!("{base}/v1") },
                "elevenlabs": { "apiKey": "el-user", "baseUrl": base },
            } }),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);
    let masked = res.json();
    assert_eq!(masked["providers"]["openai"]["apiKeyTail"], "9876");
    assert!(!masked.to_string().contains("sk-user"));
    let on_disk =
        std::fs::read_to_string(h.state.store.data_dir().root().join("media-config.json")).unwrap();
    assert!(on_disk.contains("sk-user-9876"));

    let res = h
        .post(
            &format!("/api/projects/{id}/media/generate"),
            json!({ "surface": "image", "model": "gpt-image-1", "prompt": "a red square", "output": "assets/hero.webp" }),
        )
        .await;
    assert_eq!(
        res.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&res.body)
    );
    let v = res.json();
    assert_eq!(v["name"], "assets/hero.png");
    assert_eq!(v["provider"], "openai");
    assert!(
        v["providerNote"]
            .as_str()
            .unwrap()
            .starts_with("openai/gpt-image-1")
    );
    let written = std::fs::read(h.project_dir(&id).join("assets/hero.png")).unwrap();
    assert!(written.starts_with(b"\x89PNG"));
    assert_eq!(seen.lock().unwrap().as_slice(), ["Bearer sk-user-9876"]);

    // The agent's tool route: project from the run token.
    let token = h
        .state
        .runs
        .tokens
        .issue("run-3", Some(&id), std::time::Duration::ZERO);
    let res = h
        .post_with(
            "/api/tools/media/generate",
            json!({ "surface": "audio", "model": "elevenlabs-v3", "prompt": "Chào anh", "output": "voice/intro" }),
            Some(&token),
        )
        .await;
    assert_eq!(
        res.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&res.body)
    );
    assert_eq!(res.json()["name"], "voice/intro.mp3");
    assert_eq!(
        std::fs::read(h.project_dir(&id).join("voice/intro.mp3")).unwrap(),
        b"ID3fake"
    );

    let models = h.get("/api/media/models").await.json();
    let configured: Vec<(&str, bool)> = models["providers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            (
                p["id"].as_str().unwrap(),
                p["configured"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        configured[..3],
        [("openai", true), ("fal", false), ("elevenlabs", true)]
    );
    // Track C3 added twelve more, none configured here.
    assert_eq!(configured.len(), 15);
    assert!(configured[3..].iter().all(|(_, on)| !on));
    assert!(models["models"].as_array().unwrap().len() >= 15);
    let res = h
        .post(
            "/api/projects/missing/media/generate",
            json!({ "surface": "image", "model": "gpt-image-1", "prompt": "x" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    assert_eq!(
        seen.lock().unwrap().len(),
        2,
        "no provider call for a missing project"
    );
}

/// QA-069: a saved key is dropped when its base URL changes (it must not
/// reach a new host), and the PUT says which keys went, so Settings can
/// ask for them again instead of reporting a plain "Saved".
#[tokio::test]
async fn a_new_base_url_drops_the_saved_key_and_says_so() {
    let h = harness();
    let put = |openai: Value| {
        let h = &h;
        async move {
            let res = h
                .put("/api/media/config", json!({ "providers": { "openai": openai, "fal": { "apiKey": "", "preserveApiKey": true } } }))
                .await;
            assert_eq!(res.status, StatusCode::OK);
            res.json()
        }
    };
    let v = put(json!({ "apiKey": "sk-1234", "baseUrl": "http://127.0.0.1:9/v1" })).await;
    assert_eq!(v["keyDropped"], json!([]));
    let v =
        put(json!({ "apiKey": "", "preserveApiKey": true, "baseUrl": "http://127.0.0.1:9/v1/" }))
            .await;
    assert_eq!(v["keyDropped"], json!([]), "a trailing / keeps the key");
    assert_eq!(v["providers"]["openai"]["configured"], true);
    let v =
        put(json!({ "apiKey": "", "preserveApiKey": true, "baseUrl": "http://127.0.0.1:10/v1" }))
            .await;
    assert_eq!(v["keyDropped"], json!(["openai"]), "{v}");
    assert_eq!(v["providers"]["openai"]["configured"], false);
    let v =
        put(json!({ "apiKey": "", "preserveApiKey": true, "baseUrl": "http://127.0.0.1:11/v1" }))
            .await;
    assert_eq!(v["keyDropped"], json!([]), "no key left to drop");
    let v = put(json!({ "apiKey": "sk-5678", "baseUrl": "http://127.0.0.1:9/v1" })).await;
    let v2 = put(json!({ "apiKey": "sk-9999", "baseUrl": "http://127.0.0.1:12/v1" })).await;
    assert_eq!(v["keyDropped"], json!([]));
    assert_eq!(v2["keyDropped"], json!([]), "a new key with the new URL");
}

#[tokio::test]
async fn a_dropped_key_the_environment_covers_needs_nothing() {
    let h = harness_env(Arc::new(|k: &str| {
        (k == "OPENAI_API_KEY").then(|| "sk-env-key".to_owned())
    }));
    let put = |openai: Value| {
        h.put(
            "/api/media/config",
            json!({ "providers": { "openai": openai } }),
        )
    };
    put(json!({ "apiKey": "sk-1234", "baseUrl": "http://127.0.0.1:9/v1" })).await;
    let res =
        put(json!({ "apiKey": "", "preserveApiKey": true, "baseUrl": "http://127.0.0.1:10/v1" }))
            .await;
    assert_eq!(res.status, StatusCode::OK);
    let v = res.json();
    assert_eq!(v["keyDropped"], json!([]), "{v}");
    assert_eq!(v["providers"]["openai"]["source"], "env");
    assert_eq!(v["providers"]["openai"]["configured"], true);
}

#[tokio::test]
async fn prompt_templates_carry_attribution() {
    let h = harness();
    let all = h.get("/api/prompt-templates").await.json();
    let list = all["promptTemplates"].as_array().unwrap();
    assert_eq!(
        list.len(),
        104,
        "106 upstream minus 2 without a clear license"
    );
    for t in list {
        assert!(t.get("prompt").is_none(), "list omits the prompt text");
        assert!(t.get("previewImageUrl").is_none() && t.get("previewVideoUrl").is_none());
        let license = t["source"]["license"].as_str().unwrap();
        assert!(
            ["CC-BY-4.0", "Apache-2.0", "MIT"].contains(&license),
            "{license}"
        );
    }
    assert!(
        !list
            .iter()
            .any(|t| t["id"] == "profile-avatar-seedream-high-fashion-dreamy-portrait")
    );
    let videos = h.get("/api/prompt-templates?surface=video").await.json();
    assert_eq!(videos["promptTemplates"].as_array().unwrap().len(), 58);
    let one = h
        .get("/api/prompt-templates/image/3d-stone-staircase-evolution-infographic")
        .await
        .json();
    assert!(one["promptTemplate"]["prompt"].as_str().unwrap().len() > 20);
    assert_eq!(
        h.get("/api/prompt-templates/image/..%2F..%2Fsecret")
            .await
            .status,
        StatusCode::NOT_FOUND
    );
}
