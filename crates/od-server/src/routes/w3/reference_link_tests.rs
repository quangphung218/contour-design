#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use super::*;
use std::collections::HashMap;
use std::sync::Mutex;

// ---------------------------------------------------------------------------
// A local HTTP server: GitHub Releases, or any site

/// One answer: status line, headers, body.
type Answer = (&'static str, Vec<(String, String)>, Vec<u8>);

struct Server {
    url: String,
    hits: Arc<Mutex<Vec<String>>>,
    /// Each request's head lines, as received.
    heads: Arc<Mutex<Vec<Vec<String>>>>,
}

/// Serves `routes` (path → answer) on loopback; anything else is a 404.
fn serve_routes(routes: HashMap<String, Answer>) -> Server {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let hits = Arc::new(Mutex::new(Vec::new()));
    let seen = hits.clone();
    let heads = Arc::new(Mutex::new(Vec::new()));
    let got = heads.clone();
    let routes = Arc::new(routes);
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut conn) = conn else { continue };
            let (head, _) = read_head(&conn).unwrap_or_default();
            let target = head
                .first()
                .and_then(|l| l.split(' ').nth(1))
                .unwrap_or_default()
                .to_owned();
            // A proxy sends the whole URL: keep its path.
            let path = Url::parse(&target).map_or(target.clone(), |u| u.path().to_owned());
            seen.lock().unwrap().push(path.clone());
            got.lock().unwrap().push(head.clone());
            let (status, headers, body) =
                routes
                    .get(&path)
                    .cloned()
                    .unwrap_or(("404 Not Found", vec![], b"no".to_vec()));
            let mut out = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n",
                body.len()
            );
            for (k, v) in headers {
                out.push_str(&format!("{k}: {v}\r\n"));
            }
            out.push_str("\r\n");
            let _ = conn.write_all(out.as_bytes());
            let _ = conn.write_all(&body);
        }
    });
    Server { url, hits, heads }
}

fn ok(body: &[u8]) -> Answer {
    ("200 OK", vec![], body.to_vec())
}

/// A releases page at `/r` whose latest tag is `v1`, with `asset` holding
/// `bytes` and `SHA2-256SUMS` listing `sum` for it.
fn releases(asset: &str, bytes: &[u8], sum: &str) -> Server {
    let mut r = HashMap::new();
    r.insert(
        "/r/latest".to_owned(),
        (
            "302 Found",
            vec![("Location".into(), "/r/tag/v1".into())],
            vec![],
        ),
    );
    let sums = format!("{}  other\n{sum}  {asset}\n", "0".repeat(64));
    r.insert(
        "/r/download/v1/SHA2-256SUMS".to_owned(),
        ok(sums.as_bytes()),
    );
    r.insert(format!("/r/download/v1/{asset}"), ok(bytes));
    serve_routes(r)
}

fn sha(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn files_in(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .map(|r| {
            r.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Links

#[test]
fn links_inside_this_machine_or_its_network_are_refused() {
    for l in [
        "file:///etc/passwd",
        "ftp://example.com/a.mp4",
        "http://localhost:7456/api/projects",
        "http://LOCALHOST./x",
        "http://app.localhost/x",
        "http://127.0.0.1/x",
        "http://127.1/x",
        "http://0x7f.1/x",
        "http://2130706433/x",
        "http://0.0.0.0/x",
        "http://10.1.2.3/x",
        "http://172.16.0.1/x",
        "http://172.31.255.255/x",
        "http://192.168.1.1/x",
        "http://169.254.169.254/latest/meta-data",
        "http://100.64.0.1/x",
        "http://[::1]/x",
        "http://[::]/x",
        "http://[::ffff:127.0.0.1]/x",
        "http://[::ffff:a9fe:a9fe]/x",
        "http://[fe80::1]/x",
        "http://[fd00::1]/x",
        "http://[64:ff9b::7f00:1]/x",
        "https://user:pw@10.0.0.1/x",
    ] {
        let e = parse_link(l).unwrap_err();
        assert!(e.contains("Ask the user for the video file"), "{l}: {e}");
    }
    for l in [
        "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
        "http://93.184.215.14/clip.mp4",
        "https://[2606:4700::1111]/v",
        "HTTPS://vimeo.com/1",
        "http://172.32.0.1/x",
    ] {
        assert!(parse_link(l).is_ok(), "{l}");
    }
    assert!(is_link("HTTPS://x.com/1") && is_link(" http://x") && !is_link("clip.mp4"));
    assert!(!is_link("file:///a.mp4") && !is_link("youtu.be/x"));
}

#[test]
fn a_name_that_resolves_inside_is_refused() {
    assert!(matches!(
        resolve_public("localhost", 80, public),
        Err(Resolve::Internal)
    ));
    assert!(resolve_public("127.0.0.1", 80, |_| true).is_ok());
}

// ---------------------------------------------------------------------------
// Finding yt-dlp

#[test]
fn ytdlp_is_looked_for_in_order() {
    let tmp = tempfile::tempdir().unwrap();
    let (env, sys, tools) = (
        tmp.path().join("env/yt"),
        tmp.path().join("sys"),
        tmp.path().join("tools"),
    );
    for d in [env.parent().unwrap(), &sys, &tools] {
        std::fs::create_dir_all(d).unwrap();
    }
    let name = exe("yt-dlp");
    std::fs::write(&env, "").unwrap();
    std::fs::write(sys.join(&name), "").unwrap();
    std::fs::write(tools.join(&name), "").unwrap();
    let dirs = vec![tmp.path().join("empty"), sys.clone()];
    // OD_YTDLP_PATH first.
    assert_eq!(
        find_ytdlp_with(Some(env.clone().into()), &dirs, &tools).unwrap(),
        Some(env.clone())
    );
    // One that is missing is said, never passed over.
    let e = find_ytdlp_with(Some(tmp.path().join("nope").into()), &dirs, &tools).unwrap_err();
    assert!(e.contains(YTDLP_PATH_ENV), "{e}");
    // Empty is unset.
    assert_eq!(
        find_ytdlp_with(Some("".into()), &dirs, &tools).unwrap(),
        Some(sys.join(&name))
    );
    // An installed one before Contour's own.
    assert_eq!(
        find_ytdlp_with(None, &dirs, &tools).unwrap(),
        Some(sys.join(&name))
    );
    assert_eq!(
        find_ytdlp_with(None, &[], &tools).unwrap(),
        Some(tools.join(&name))
    );
    std::fs::remove_file(tools.join(&name)).unwrap();
    assert_eq!(find_ytdlp_with(None, &[], &tools).unwrap(), None);
    // A folder named yt-dlp is not one.
    std::fs::create_dir(tools.join(&name)).unwrap();
    assert_eq!(find_ytdlp_with(None, &[], &tools).unwrap(), None);
}

#[test]
fn each_machine_gets_its_own_build() {
    assert_eq!(asset_name("macos", "aarch64"), Some("yt-dlp_macos"));
    assert_eq!(asset_name("macos", "x86_64"), Some("yt-dlp_macos"));
    assert_eq!(asset_name("linux", "x86_64"), Some("yt-dlp_linux"));
    assert_eq!(asset_name("linux", "aarch64"), Some("yt-dlp_linux_aarch64"));
    assert_eq!(asset_name("windows", "x86_64"), Some("yt-dlp.exe"));
    assert_eq!(asset_name("windows", "aarch64"), Some("yt-dlp_arm64.exe"));
    assert_eq!(asset_name("freebsd", "x86_64"), None);
    // This machine has one (CI runs on these).
    assert!(asset_name(std::env::consts::OS, std::env::consts::ARCH).is_some());
}

#[test]
fn the_checksum_is_read_for_the_file_named() {
    let a = "a".repeat(64);
    let b = "B".repeat(64);
    let sums = format!("{a}  yt-dlp\n{b} *yt-dlp_macos\nzz  yt-dlp_linux\n");
    assert_eq!(listed_sha256(&sums, "yt-dlp"), Some(a));
    assert_eq!(listed_sha256(&sums, "yt-dlp_macos"), Some("b".repeat(64)));
    assert_eq!(listed_sha256(&sums, "yt-dlp_linux"), None);
    assert_eq!(listed_sha256(&sums, "yt-dlp.exe"), None);
}

// ---------------------------------------------------------------------------
// Installing yt-dlp

const SCRIPT: &[u8] = b"#!/bin/sh\necho installed-ytdlp\n";

#[test]
fn a_build_whose_checksum_matches_is_installed_and_runs() {
    let tmp = tempfile::tempdir().unwrap();
    let tools = tmp.path().join("tools");
    let srv = releases("yt-dlp_test", SCRIPT, &sha(SCRIPT));
    let got = install_asset(&tools, &format!("{}/r", srv.url), "yt-dlp_test").unwrap();
    assert_eq!(got, tools.join(exe("yt-dlp")));
    assert_eq!(std::fs::read(&got).unwrap(), SCRIPT);
    // Only the build: no download left beside it.
    assert_eq!(files_in(&tools), vec![exe("yt-dlp")]);
    // The tag `latest` named, both files from that tag.
    let hits = srv.hits.lock().unwrap().clone();
    assert_eq!(
        hits,
        [
            "/r/latest",
            "/r/download/v1/SHA2-256SUMS",
            "/r/download/v1/yt-dlp_test"
        ]
    );
    #[cfg(unix)]
    {
        let out = Command::new(&got).output().unwrap();
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim(),
            "installed-ytdlp"
        );
    }
    // Found there next time.
    assert_eq!(find_ytdlp_with(None, &[], &tools).unwrap(), Some(got));
}

#[test]
fn a_build_whose_checksum_does_not_match_is_removed_and_never_run() {
    let tmp = tempfile::tempdir().unwrap();
    let tools = tmp.path().join("tools");
    let srv = releases("yt-dlp_test", SCRIPT, &sha(b"something else"));
    let e = install_asset(&tools, &format!("{}/r", srv.url), "yt-dlp_test").unwrap_err();
    assert!(e.contains("removed it and did not run it"), "{e}");
    assert!(e.contains(&sha(SCRIPT)), "{e}");
    assert!(files_in(&tools).is_empty(), "{:?}", files_in(&tools));
    assert_eq!(find_ytdlp_with(None, &[], &tools).unwrap(), None);
}

#[test]
fn a_build_the_sums_do_not_list_is_not_downloaded() {
    let tmp = tempfile::tempdir().unwrap();
    let tools = tmp.path().join("tools");
    let srv = releases("yt-dlp_other", SCRIPT, &sha(SCRIPT));
    let e = install_asset(&tools, &format!("{}/r", srv.url), "yt-dlp_test").unwrap_err();
    assert!(e.contains("lists no checksum"), "{e}");
    assert!(files_in(&tools).is_empty());
    assert!(
        !srv.hits
            .lock()
            .unwrap()
            .iter()
            .any(|h| h.ends_with("yt-dlp_test"))
    );
}

#[test]
fn no_network_is_said_as_such() {
    // A port nothing listens on.
    let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let tmp = tempfile::tempdir().unwrap();
    let e = install_asset(
        &tmp.path().join("tools"),
        &format!("http://127.0.0.1:{port}/r"),
        "yt-dlp_test",
    )
    .unwrap_err();
    assert!(e.contains("no network connection"), "{e}");
    assert!(e.contains("Ask the user for the video file"), "{e}");
}

// ---------------------------------------------------------------------------
// The gate

fn through(gate: &Gate, request: &str) -> String {
    let mut c = TcpStream::connect(gate.addr).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    c.write_all(request.as_bytes()).unwrap();
    let mut out = String::new();
    let _ = c.read_to_string(&mut out);
    out
}

#[test]
fn the_gate_refuses_this_machine_however_it_is_asked() {
    let site = serve_routes(HashMap::from([("/secret".to_owned(), ok(b"inside"))]));
    let port = site.url.rsplit(':').next().unwrap();
    let gate = Gate::start(public).unwrap();
    for req in [
        format!("CONNECT 127.0.0.1:{port} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"),
        format!("CONNECT localhost:{port} HTTP/1.1\r\n\r\n"),
        format!("CONNECT [::1]:{port} HTTP/1.1\r\n\r\n"),
        format!("GET http://127.0.0.1:{port}/secret HTTP/1.1\r\nHost: x\r\n\r\n"),
        format!("GET http://localhost:{port}/secret HTTP/1.1\r\n\r\n"),
    ] {
        let out = through(&gate, &req);
        assert!(
            out.starts_with(&format!("HTTP/1.1 403 {GATE_REFUSAL}")),
            "{req}: {out}"
        );
        assert!(!out.contains("inside"), "{out}");
    }
    // A target that is not a URL, or not http, goes nowhere.
    for req in [
        "GET /secret HTTP/1.1\r\n\r\n",
        "GET ftp://x/ HTTP/1.1\r\n\r\n",
    ] {
        assert!(through(&gate, req).starts_with("HTTP/1.1 400"), "{req}");
    }
    assert!(site.hits.lock().unwrap().is_empty());
}

#[test]
fn the_gate_passes_on_what_it_allows() {
    let site = serve_routes(HashMap::from([("/clip".to_owned(), ok(b"film bytes"))]));
    let port = site.url.rsplit(':').next().unwrap();
    let gate = Gate::start(|_| true).unwrap();
    let out = through(
        &gate,
        &format!(
            "GET http://127.0.0.1:{port}/clip HTTP/1.1\r\nHost: 127.0.0.1\r\nProxy-Connection: keep-alive\r\n\r\n"
        ),
    );
    assert!(out.starts_with("HTTP/1.1 200"), "{out}");
    assert!(out.ends_with("film bytes"), "{out}");
    // One request per connection: a next one on it could name another host.
    let head = site.heads.lock().unwrap()[0].clone();
    assert!(head.iter().any(|l| l == "Connection: close"), "{head:?}");
    assert!(
        !head.iter().any(|l| l.starts_with("Proxy-Connection")),
        "{head:?}"
    );
    // A tunnel: the client speaks to the site itself after the 200.
    let out = through(
        &gate,
        &format!("CONNECT 127.0.0.1:{port} HTTP/1.1\r\n\r\nGET /clip HTTP/1.1\r\nHost: x\r\n\r\n"),
    );
    assert!(
        out.starts_with("HTTP/1.1 200 Connection established"),
        "{out}"
    );
    assert!(out.ends_with("film bytes"), "{out}");
    assert_eq!(site.hits.lock().unwrap().len(), 2);
}

// ---------------------------------------------------------------------------
// Downloading

#[test]
fn each_way_a_download_fails_is_told() {
    let u = "https://example.com/v";
    for (log, want) in [
        (
            "[youtube] x: Downloading webpage\n[download] Skipping x: does not pass filter (duration <=? 180 & !is_live), skipping ..\n",
            "longer than 180 s",
        ),
        (
            "[download] File is larger than max-filesize (300000000 bytes > 209715200 bytes). Aborting.\n",
            "larger than 200 MB",
        ),
        (
            "ERROR: [youtube] x: Requested format is not available. Use --list-formats",
            "no MP4 or WebM version at most 720p",
        ),
        (
            "ERROR: [generic] Unable to download webpage: <urlopen error [Errno 8] nodename nor servname provided, or not known>",
            "no network connection",
        ),
        (
            "ERROR: Unable to download webpage: Tunnel connection failed: 403 Address blocked by Contour",
            "this machine or its local network",
        ),
        (
            "ERROR: [youtube] x: Private video. Sign in if you've been granted access",
            "could not download a video from https://example.com/v: [youtube] x: Private video",
        ),
        ("", "yt-dlp wrote no video"),
    ] {
        let m = why_not(
            u,
            if log.is_empty() {
                "yt-dlp wrote no video"
            } else {
                log
            },
        );
        assert!(m.contains(want), "{log}: {m}");
        assert!(m.ends_with(ASK_FOR_FILE), "{m}");
        assert!(!m.contains(".."), "{m}");
    }
}

#[test]
fn ytdlp_is_told_the_limits_and_never_reads_the_link_as_an_option() {
    let a: Vec<String> = ytdlp_args(
        "--exec=touch /tmp/x",
        Path::new("/d"),
        Path::new("/ff"),
        "http://127.0.0.1:9",
    )
    .into_iter()
    .map(|s| s.to_string_lossy().into_owned())
    .collect();
    let at = |k: &str| a.iter().position(|x| x == k).unwrap();
    assert_eq!(a[at("--max-filesize") + 1], "200M");
    assert_eq!(a[at("--match-filter") + 1], "duration <=? 180 & !is_live");
    assert_eq!(a[at("--proxy") + 1], "http://127.0.0.1:9");
    assert!(a[at("-f") + 1].contains("height<=720"));
    assert!(!a[at("-f") + 1].contains("mkv"));
    assert!(a.contains(&"--ignore-config".to_owned()) && a.contains(&"--no-playlist".to_owned()));
    // `--max-downloads` makes a good download exit 101: not used.
    assert!(!a.iter().any(|x| x == "--max-downloads"));
    assert_eq!(a[a.len() - 2], "--");
    assert_eq!(a[a.len() - 1], "--exec=touch /tmp/x");
}

/// A yt-dlp of `body` (sh) in `dir`.
#[cfg(unix)]
fn fake_ytdlp(dir: &Path, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt as _;
    let p = dir.join("yt-dlp");
    std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

/// Where the fake writes: the folder after `-P`.
#[cfg(unix)]
const OUT_DIR: &str = r#"while [ "$1" != "-P" ]; do shift; done; out="$2""#;

#[cfg(unix)]
fn run_fake(body: &str) -> (Result<PathBuf, String>, tempfile::TempDir) {
    let tmp = tempfile::tempdir().unwrap();
    let (film, logs) = (tmp.path().join("film"), tmp.path().join("logs"));
    std::fs::create_dir(&film).unwrap();
    std::fs::create_dir(&logs).unwrap();
    let y = fake_ytdlp(tmp.path(), body);
    let r = download(
        &y,
        Path::new("/ff"),
        "https://example.com/v",
        &film,
        &logs,
        Duration::from_secs(20),
    );
    (r, tmp)
}

#[cfg(unix)]
#[test]
fn a_download_that_ends_with_101_is_a_film() {
    // yt-dlp ends a run its download limit stopped with 101.
    let (r, _tmp) = run_fake(&format!(
        "{OUT_DIR}\nprintf film > \"$out/My_clip.mp4\"\nexit 101"
    ));
    let film = r.unwrap();
    assert_eq!(film.file_name().unwrap(), "My_clip.mp4");
    let (r, _tmp) = run_fake(&format!("{OUT_DIR}\nprintf film > \"$out/a.webm\""));
    assert!(r.is_ok());
}

#[cfg(unix)]
#[test]
fn a_download_that_writes_no_film_says_why() {
    // Filters and the size limit print on stdout and end with 0.
    let (r, _t) = run_fake(
        "echo '[download] x does not pass filter (duration <=? 180 & !is_live), skipping'",
    );
    assert!(r.unwrap_err().contains("longer than 180 s"));
    let (r, _t) = run_fake(
        "echo '[download] File is larger than max-filesize (1 bytes > 0 bytes). Aborting.'",
    );
    assert!(r.unwrap_err().contains("larger than 200 MB"));
    let (r, _t) = run_fake("exit 0");
    assert!(r.unwrap_err().contains("yt-dlp wrote no video"));
    let (r, _t) = run_fake("echo 'ERROR: Unsupported URL: https://example.com/v' >&2; exit 1");
    assert!(r.unwrap_err().contains("Unsupported URL"));
    // A film in another container is not taken.
    let (r, _t) = run_fake(&format!("{OUT_DIR}\nprintf film > \"$out/a.mkv\""));
    assert!(r.is_err());
    // A film written by a run that failed is not taken either.
    let (r, _t) = run_fake(&format!(
        "{OUT_DIR}\nprintf film > \"$out/a.mp4\"; echo 'ERROR: broke' >&2; exit 1"
    ));
    assert!(r.unwrap_err().contains("broke"));
}

#[cfg(unix)]
#[test]
fn a_download_too_long_or_too_large_is_stopped_with_what_it_started() {
    let tmp = tempfile::tempdir().unwrap();
    let (film, logs) = (tmp.path().join("film"), tmp.path().join("logs"));
    std::fs::create_dir(&film).unwrap();
    std::fs::create_dir(&logs).unwrap();
    let pid = tmp.path().join("child.pid");
    // A child of yt-dlp (as ffmpeg is) that would outlive it.
    let y = fake_ytdlp(
        tmp.path(),
        &format!("sleep 30 &\necho $! > '{}'\nwait", pid.display()),
    );
    let started = Instant::now();
    let e = download(
        &y,
        Path::new("/ff"),
        "https://e.com/v",
        &film,
        &logs,
        // A new script's first start can wait on the system's scan.
        Duration::from_secs(5),
    )
    .unwrap_err();
    assert!(e.contains("was stopped"), "{e}");
    assert!(started.elapsed() < Duration::from_secs(20));
    let child: i32 = std::fs::read_to_string(&pid)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let gone = || nix::sys::signal::kill(nix::unistd::Pid::from_raw(child), None).is_err();
    let t = Instant::now();
    while !gone() && t.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(gone(), "the child yt-dlp started still runs");

    // Writing past the limit is stopped before it ends.
    let big = tempfile::tempdir().unwrap();
    let (film, logs) = (big.path().join("film"), big.path().join("logs"));
    std::fs::create_dir(&film).unwrap();
    std::fs::create_dir(&logs).unwrap();
    let y = fake_ytdlp(
        big.path(),
        &format!(
            "{OUT_DIR}\ntruncate -s 300m \"$out/a.mp4.part\" 2>/dev/null || dd if=/dev/zero of=\"$out/a.mp4.part\" bs=1 count=0 seek=300m 2>/dev/null\nsleep 30"
        ),
    );
    let e = download(
        &y,
        Path::new("/ff"),
        "https://e.com/v",
        &film,
        &logs,
        Duration::from_secs(20),
    )
    .unwrap_err();
    assert!(e.contains("larger than 200 MB"), "{e}");
}

#[test]
fn a_saved_film_never_replaces_a_file() {
    let tmp = tempfile::tempdir().unwrap();
    let film = tmp.path().join("My clip!.mp4");
    std::fs::write(&film, "new").unwrap();
    let base = tmp.path().join("p");
    std::fs::create_dir_all(base.join("reference")).unwrap();
    std::fs::write(base.join("reference/My-clip.mp4"), "the user's").unwrap();
    let got = save(&film, &base).unwrap();
    assert_eq!(got.rel, "reference/My-clip-2.mp4");
    assert_eq!(
        std::fs::read_to_string(base.join("reference/My-clip.mp4")).unwrap(),
        "the user's"
    );
    assert_eq!(std::fs::read_to_string(&got.path).unwrap(), "new");
    #[cfg(unix)]
    {
        // A link planted at the next name is never written through.
        let target = tmp.path().join("target");
        std::fs::write(&target, "keep").unwrap();
        std::os::unix::fs::symlink(&target, base.join("reference/My-clip-3.mp4")).unwrap();
        let got = save(&film, &base).unwrap();
        assert_eq!(got.rel, "reference/My-clip-4.mp4");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep");
    }
}

/// Nothing downloads in the background: yt-dlp is installed only by
/// [`fetch`], which only the reference command (route and CLI) calls. Any
/// mention counts (a call, a `use`, a function passed as a value), in any
/// crate's sources, outside comments and the definitions themselves.
#[test]
fn only_the_reference_command_downloads() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut found = Vec::new();
    let mut stack = vec![root.join("crates"), root.join("apps")];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            if p.is_dir() {
                if !matches!(name.as_str(), "target" | "node_modules" | "tests" | "e2e") {
                    stack.push(p);
                }
                continue;
            }
            if p.extension().is_none_or(|x| x != "rs") || name == "reference_link_tests.rs" {
                continue;
            }
            let src = std::fs::read_to_string(&p).unwrap();
            for l in src.lines() {
                let code = l.trim_start();
                if code.starts_with("//") || code.starts_with("pub fn ") || code.starts_with("fn ")
                {
                    continue;
                }
                let install = code.contains("install_ytdlp") || code.contains("install_asset");
                let fetch = code.contains("reference_link") && code.contains("fetch");
                if install || fetch {
                    found.push(format!("{name}: {}", code.trim()));
                }
            }
        }
    }
    let allowed = ["reference_link.rs", "reference.rs", "media_cmd.rs"];
    let outside: Vec<&String> = found
        .iter()
        .filter(|f| !allowed.iter().any(|a| f.starts_with(&format!("{a}:"))))
        .collect();
    assert!(
        outside.is_empty(),
        "a download outside the reference command: {outside:?}"
    );
    // The route and the CLI each fetch once; fetch installs, nothing else.
    let count = |file: &str, what: &str| {
        found
            .iter()
            .filter(|f| f.starts_with(&format!("{file}:")) && f.contains(what))
            .count()
    };
    assert_eq!(count("reference.rs", "fetch("), 1, "{found:?}");
    assert_eq!(count("media_cmd.rs", "fetch("), 1, "{found:?}");
    assert_eq!(count("reference_link.rs", "install_ytdlp("), 1, "{found:?}");
    assert_eq!(count("reference_link.rs", "install_asset("), 1, "{found:?}");
}
