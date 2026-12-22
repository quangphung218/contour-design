//! `od media reference <url>`: a link is downloaded with yt-dlp, then read
//! like a file. No test reaches the network: a local server plays yt-dlp's
//! GitHub Releases, yt-dlp is a script that copies a film made here with
//! ffmpeg, and the link is a public address written as a number (no DNS),
//! which the script never opens. Unix only (the script is `sh`).
#![cfg(unix)]
#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use od_server::routes::w3::reference::find_tools;
use od_server::routes::w3::reference_link::asset_name;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const OD: &str = env!("CARGO_BIN_EXE_od");
/// A public address (no DNS); the fake yt-dlp never opens it.
const LINK: &str = "http://93.184.215.14/watch?v=clip";

fn ffmpeg() -> Option<PathBuf> {
    match find_tools() {
        Ok(t) => Some(t.ffmpeg),
        Err(e) => {
            eprintln!("skipping: no ffmpeg/ffprobe on this machine ({e})");
            None
        }
    }
}

/// 3 s, 160×120, with a tone.
fn film(ffmpeg: &Path, out: &Path) {
    let res = Command::new(ffmpeg)
        .args(["-hide_banner", "-v", "error", "-nostdin", "-y"])
        .args([
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=160x120:rate=10:duration=3",
        ])
        .args(["-f", "lavfi", "-i", "sine=frequency=440:duration=3"])
        .args([
            "-c:v",
            "mpeg4",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-shortest",
        ])
        .arg(out)
        .output()
        .unwrap();
    assert!(
        res.status.success(),
        "{}",
        String::from_utf8_lossy(&res.stderr)
    );
}

/// A yt-dlp that writes its arguments to `$FAKE_YTDLP_LOG`, then copies
/// `$FAKE_FILM` into its `-P` folder and ends as the real one does after a
/// download its limit stopped (101).
const FAKE: &str = r#"#!/bin/sh
printf '%s\n' "$@" > "$FAKE_YTDLP_LOG"
while [ "$1" != "-P" ]; do shift; done
cp "$FAKE_FILM" "$2/Test_clip.mp4"
exit 101
"#;

/// A yt-dlp that a filter stopped: says so on stdout, ends with 0.
const FILTERED: &str = r#"#!/bin/sh
printf '%s\n' "$@" > "$FAKE_YTDLP_LOG"
echo "[download] clip does not pass filter (duration <=? 180 & !is_live), skipping .."
"#;

fn script(dir: &Path, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt as _;
    let p = dir.join("fake-yt-dlp");
    std::fs::write(&p, body).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

struct Releases {
    url: String,
    hits: Arc<Mutex<Vec<String>>>,
}

/// yt-dlp's releases page at `<url>/r`: `latest` is `2099.1.1`, whose
/// build for this machine is `build`, listed in `SHA2-256SUMS` as `sum`.
fn releases(build: &[u8], sum: &str) -> Releases {
    let asset = asset_name(std::env::consts::OS, std::env::consts::ARCH).unwrap();
    let mut routes: HashMap<String, (String, Vec<u8>)> = HashMap::new();
    routes.insert(
        "/r/latest".into(),
        ("302 Found\r\nLocation: /r/tag/2099.1.1".into(), vec![]),
    );
    routes.insert(
        "/r/download/2099.1.1/SHA2-256SUMS".into(),
        ("200 OK".into(), format!("{sum}  {asset}\n").into_bytes()),
    );
    routes.insert(
        format!("/r/download/2099.1.1/{asset}"),
        ("200 OK".into(), build.to_vec()),
    );
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let hits = Arc::new(Mutex::new(Vec::new()));
    let seen = hits.clone();
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut conn) = conn else { continue };
            let mut first = String::new();
            let mut reader = BufReader::new(conn.try_clone().unwrap());
            reader.read_line(&mut first).unwrap();
            loop {
                let mut l = String::new();
                if reader.read_line(&mut l).unwrap() == 0 || l.trim().is_empty() {
                    break;
                }
            }
            let path = first.split(' ').nth(1).unwrap_or_default().to_owned();
            seen.lock().unwrap().push(path.clone());
            let (status, body) = routes
                .get(&path)
                .cloned()
                .unwrap_or(("404 Not Found".into(), vec![]));
            let _ = write!(
                conn,
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = conn.write_all(&body);
        }
    });
    Releases { url, hits }
}

fn sha(b: &[u8]) -> String {
    hex::encode(Sha256::digest(b))
}

fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// `od` in `cwd`, with no yt-dlp of this machine's in sight.
fn od(cwd: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    Command::new(OD)
        .args(args)
        .current_dir(cwd)
        .env_remove("OD_PROJECT_ID")
        .env_remove("OD_RUN_ID")
        .env_remove("OD_FFMPEG_PATH")
        .env_remove("OD_YTDLP_PATH")
        .env_remove("OD_YTDLP_RELEASES_URL")
        .env("OD_YTDLP_SYSTEM", "0")
        .envs(env.iter().copied())
        .output()
        .unwrap()
}

fn files(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .map(|r| {
            r.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn a_link_downloads_ytdlp_once_checks_it_and_reads_the_film() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let tmp = tempfile::tempdir().unwrap();
    let (work, data) = (tmp.path().join("work"), tmp.path().join("data"));
    std::fs::create_dir_all(&work).unwrap();
    let src = tmp.path().join("src.mp4");
    film(&ffmpeg, &src);
    let srv = releases(FAKE.as_bytes(), &sha(FAKE.as_bytes()));
    let log = tmp.path().join("args.txt");
    let releases_url = format!("{}/r", srv.url);
    let env = [
        ("OD_DATA_DIR", data.to_str().unwrap()),
        ("OD_YTDLP_RELEASES_URL", releases_url.as_str()),
        ("FAKE_FILM", src.to_str().unwrap()),
        ("FAKE_YTDLP_LOG", log.to_str().unwrap()),
    ];
    let out = od(&work, &["media", "reference", LINK], &env);
    assert!(out.status.success(), "{}", text(&out));
    // Installed in <data>/tools from the release, then run.
    assert_eq!(files(&data.join("tools")), ["yt-dlp"]);
    assert_eq!(
        std::fs::read(data.join("tools/yt-dlp")).unwrap(),
        FAKE.as_bytes()
    );
    let asset = asset_name(std::env::consts::OS, std::env::consts::ARCH).unwrap();
    assert_eq!(
        *srv.hits.lock().unwrap(),
        [
            "/r/latest".to_owned(),
            "/r/download/2099.1.1/SHA2-256SUMS".to_owned(),
            format!("/r/download/2099.1.1/{asset}")
        ]
    );
    // The film beside its reference folder, read as a file.
    assert_eq!(
        std::fs::read(work.join("reference/Test_clip.mp4")).unwrap(),
        std::fs::read(&src).unwrap()
    );
    let facts: Value = serde_json::from_slice(
        &std::fs::read(work.join("reference/Test_clip/facts.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(facts["source"], "Test_clip.mp4");
    assert!(work.join("reference/Test_clip/contact-sheet.png").is_file());
    assert!(
        text(&out).contains("video\treference/Test_clip.mp4"),
        "{}",
        text(&out)
    );
    // yt-dlp went through Contour's gate, with the link after `--`.
    let args: Vec<String> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    let proxy = args.iter().position(|a| a == "--proxy").unwrap();
    assert!(args[proxy + 1].starts_with("http://127.0.0.1:"), "{args:?}");
    assert_eq!(args[args.len() - 2..], ["--".to_owned(), LINK.to_owned()]);

    // The second time, the installed copy: no request to the releases.
    let out = od(&work, &["media", "reference", LINK], &env);
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(srv.hits.lock().unwrap().len(), 3);
    // A new name, never over the first film.
    assert!(work.join("reference/Test_clip-2.mp4").is_file());
    assert!(work.join("reference/Test_clip-2/facts.json").is_file());
}

#[test]
fn a_build_whose_checksum_does_not_match_never_runs() {
    let Some(_) = ffmpeg() else { return };
    let tmp = tempfile::tempdir().unwrap();
    let (work, data) = (tmp.path().join("work"), tmp.path().join("data"));
    std::fs::create_dir_all(&work).unwrap();
    let srv = releases(FAKE.as_bytes(), &sha(b"another build"));
    let log = tmp.path().join("args.txt");
    let releases_url = format!("{}/r", srv.url);
    let out = od(
        &work,
        &["media", "reference", LINK],
        &[
            ("OD_DATA_DIR", data.to_str().unwrap()),
            ("OD_YTDLP_RELEASES_URL", releases_url.as_str()),
            ("FAKE_YTDLP_LOG", log.to_str().unwrap()),
        ],
    );
    assert!(!out.status.success());
    let all = text(&out);
    assert!(all.contains("removed it and did not run it"), "{all}");
    assert!(all.contains("Ask the user for the video file"), "{all}");
    assert!(
        files(&data.join("tools")).is_empty(),
        "{:?}",
        files(&data.join("tools"))
    );
    assert!(!log.exists(), "the build ran");
    assert!(!work.join("reference").exists());
}

#[test]
fn links_inside_this_machine_are_refused_before_anything_runs() {
    let tmp = tempfile::tempdir().unwrap();
    let log = tmp.path().join("args.txt");
    let fake = script(tmp.path(), FAKE);
    for l in [
        "http://127.0.0.1:7456/api/projects",
        "http://localhost/x",
        "http://169.254.169.254/latest/meta-data/",
        "http://192.168.1.1/",
        "http://10.0.0.8/v.mp4",
        "http://[::1]/x",
        "http://2130706433/x",
    ] {
        for args in [
            vec!["media", "reference", l],
            vec!["media", "reference", l, "--project", "p1"],
        ] {
            let out = od(
                tmp.path(),
                &args,
                &[
                    ("OD_DAEMON_URL", "http://127.0.0.1:0"),
                    ("OD_YTDLP_PATH", fake.to_str().unwrap()),
                    ("FAKE_YTDLP_LOG", log.to_str().unwrap()),
                ],
            );
            assert!(!out.status.success(), "{args:?}");
            let all = text(&out);
            assert!(all.contains("this machine or its local network"), "{all}");
        }
    }
    assert!(!log.exists());
    assert!(!tmp.path().join("reference").exists());
}

#[test]
fn a_host_that_does_not_resolve_is_told_as_no_network() {
    let Some(_) = ffmpeg() else { return };
    let tmp = tempfile::tempdir().unwrap();
    let log = tmp.path().join("args.txt");
    let fake = script(tmp.path(), FAKE);
    // A label of more than 63 bytes is no DNS name (RFC 1035): the resolver
    // refuses it without asking the network. Some providers' DNS answers
    // every unknown name, `.invalid` too, with an address of their own.
    let link = format!("https://{}.invalid/watch?v=1", "a".repeat(64));
    let out = od(
        tmp.path(),
        &["media", "reference", link.as_str()],
        &[
            ("OD_YTDLP_PATH", fake.to_str().unwrap()),
            ("FAKE_YTDLP_LOG", log.to_str().unwrap()),
        ],
    );
    assert!(!out.status.success());
    let all = text(&out);
    assert!(all.contains("no network connection"), "{all}");
    assert!(all.contains("Ask the user for the video file"), "{all}");
    assert!(!log.exists());
}

#[test]
fn a_video_too_long_is_told_and_nothing_is_written() {
    let Some(_) = ffmpeg() else { return };
    let tmp = tempfile::tempdir().unwrap();
    let log = tmp.path().join("args.txt");
    let fake = script(tmp.path(), FILTERED);
    let out = od(
        tmp.path(),
        &["media", "reference", LINK],
        &[
            ("OD_YTDLP_PATH", fake.to_str().unwrap()),
            ("FAKE_YTDLP_LOG", log.to_str().unwrap()),
        ],
    );
    assert!(!out.status.success());
    let all = text(&out);
    assert!(all.contains("longer than 180 s"), "{all}");
    assert!(all.contains("Ask the user for the video file"), "{all}");
    assert!(log.exists(), "yt-dlp ran");
    assert!(!tmp.path().join("reference").exists());
}

// ---------------------------------------------------------------------------
// Through the daemon

use crate::daemon;

use daemon::Daemon;

fn start(env: &[(&str, &str)]) -> Daemon {
    daemon::start(
        3,
        &["daemon", "start", "--port", "0"],
        |cmd, _| {
            cmd.env("OD_YTDLP_SYSTEM", "0")
                .env_remove("OD_LOG_FILE")
                .env_remove("OD_FFMPEG_PATH")
                .envs(env.iter().copied());
        },
        |d| client(d, &["daemon", "status"]).status.success(),
    )
}

fn client(d: &Daemon, args: &[&str]) -> Output {
    od(
        &std::env::temp_dir(),
        args,
        &[("OD_DAEMON_URL", d.url.as_str())],
    )
}

#[test]
fn with_a_project_the_film_and_its_folder_land_in_the_project() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("src.mp4");
    film(&ffmpeg, &src);
    let log = tmp.path().join("args.txt");
    let fake = script(tmp.path(), FAKE);
    let d = start(&[
        ("OD_YTDLP_PATH", fake.to_str().unwrap()),
        ("FAKE_FILM", src.to_str().unwrap()),
        ("FAKE_YTDLP_LOG", log.to_str().unwrap()),
    ]);
    let out = client(
        &d,
        &[
            "--json", "project", "create", "--name", "Film", "--kind", "video",
        ],
    );
    assert!(out.status.success(), "{}", text(&out));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    let pid = v["project"]["id"].as_str().unwrap().to_owned();
    let dir = d.data.join("projects").join(&pid);
    let out = client(&d, &["media", "reference", LINK, "--project", &pid]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(dir.join("reference/Test_clip.mp4").is_file());
    assert!(dir.join("reference/Test_clip/facts.json").is_file());
    let all = text(&out);
    assert!(
        all.contains(&format!(
            "video\t{}",
            dir.join("reference/Test_clip.mp4").display()
        )),
        "{all}"
    );
    // --json says where the film is, as a project path.
    let out = client(
        &d,
        &[
            "--json",
            "media",
            "reference",
            LINK,
            "--project",
            &pid,
            "--out",
            "ref",
        ],
    );
    assert!(out.status.success(), "{}", text(&out));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(
        v["video"]
            .as_str()
            .unwrap()
            .ends_with("reference/Test_clip-2.mp4"),
        "{v}"
    );
    assert!(dir.join("ref/facts.json").is_file());
    // A refusal reads as the user's sentence, not an HTTP status.
    let out = client(
        &d,
        &[
            "media",
            "reference",
            "http://192.168.0.1/v",
            "--project",
            &pid,
        ],
    );
    assert!(!out.status.success());
    let all = text(&out);
    assert!(
        all.starts_with("error: http://192.168.0.1/v points to this machine"),
        "{all}"
    );
}

// ---------------------------------------------------------------------------
// A download longer than the agent's shell waits (`--timeout`)

/// A yt-dlp that counts its runs in `$FAKE_YTDLP_RUNS`, takes 4 s, then
/// copies `$FAKE_FILM` as the real one does (101).
const SLOW: &str = r#"#!/bin/sh
echo run >> "$FAKE_YTDLP_RUNS"
sleep 4
while [ "$1" != "-P" ]; do shift; done
cp "$FAKE_FILM" "$2/Test_clip.mp4"
echo done >> "$FAKE_YTDLP_RUNS"
exit 101
"#;

/// [`SLOW`], but a filter stops it: stdout, exit 0, no film.
const SLOW_FILTERED: &str = r#"#!/bin/sh
echo run >> "$FAKE_YTDLP_RUNS"
sleep 4
echo "[download] clip does not pass filter (duration <=? 180 & !is_live), skipping .."
echo done >> "$FAKE_YTDLP_RUNS"
"#;

/// A daemon whose yt-dlp is `body`, a project in it, and the runs file.
fn slow_daemon(tmp: &Path, ffmpeg: &Path, body: &str) -> (Daemon, String, PathBuf, PathBuf) {
    let src = tmp.join("src.mp4");
    film(ffmpeg, &src);
    let runs = tmp.join("runs.txt");
    let fake = script(tmp, body);
    let d = start(&[
        ("OD_YTDLP_PATH", fake.to_str().unwrap()),
        ("FAKE_FILM", src.to_str().unwrap()),
        ("FAKE_YTDLP_RUNS", runs.to_str().unwrap()),
    ]);
    let out = client(
        &d,
        &[
            "--json", "project", "create", "--name", "Film", "--kind", "video",
        ],
    );
    assert!(out.status.success(), "{}", text(&out));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    let pid = v["project"]["id"].as_str().unwrap().to_owned();
    let dir = d.data.join("projects").join(&pid);
    (d, pid, dir, runs)
}

fn count(runs: &Path, what: &str) -> usize {
    std::fs::read_to_string(runs)
        .unwrap_or_default()
        .lines()
        .filter(|l| *l == what)
        .count()
}

/// Waits (at most 60 s) for `done`.
fn until(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !done() {
        assert!(Instant::now() < deadline, "never: {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn a_download_past_the_timeout_goes_on_and_the_same_command_waits_for_it() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let tmp = tempfile::tempdir().unwrap();
    let (d, pid, dir, runs) = slow_daemon(tmp.path(), &ffmpeg, SLOW);
    let args = [
        "media",
        "reference",
        LINK,
        "--project",
        &pid,
        "--timeout",
        "1",
    ];
    let out = client(&d, &args);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out));
    let all = text(&out);
    assert!(all.contains(&format!("still downloading {LINK}")), "{all}");
    assert!(all.contains("run the same command again"), "{all}");
    // Run again while it downloads: it waits for that one.
    let out = client(&d, &["media", "reference", LINK, "--project", &pid]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(dir.join("reference/Test_clip.mp4").is_file());
    assert!(!dir.join("reference/Test_clip-2.mp4").exists());
    assert_eq!(count(&runs, "run"), 1, "one download");
}

#[test]
fn a_download_that_fails_after_the_timeout_tells_why_to_the_next_run() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let tmp = tempfile::tempdir().unwrap();
    let (d, pid, dir, runs) = slow_daemon(tmp.path(), &ffmpeg, SLOW_FILTERED);
    let args = [
        "media",
        "reference",
        LINK,
        "--project",
        &pid,
        "--timeout",
        "1",
    ];
    let out = client(&d, &args);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out));
    // Failed while nobody waited: the next run is told why, once.
    until("yt-dlp ended", || count(&runs, "done") == 1);
    let out = client(&d, &args);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    let all = text(&out);
    assert!(all.contains("longer than 180 s"), "{all}");
    assert_eq!(
        count(&runs, "run"),
        1,
        "the failure was read, not run again"
    );
    assert!(!dir.join("reference").exists());
    // Read once: the run after tries again.
    let out = client(&d, &args);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out));
    assert_eq!(count(&runs, "run"), 2);
}

/// A download is shared by one link and one `--out` only: the same link
/// into another folder, while the first still downloads, is a download of
/// its own that answers its own folder.
#[test]
fn the_same_link_into_another_folder_does_not_wait_for_the_first() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let tmp = tempfile::tempdir().unwrap();
    let (d, pid, dir, runs) = slow_daemon(tmp.path(), &ffmpeg, SLOW);
    let into = |out: &'static str, timeout: Option<&'static str>| {
        let mut args = vec![
            "--json",
            "media",
            "reference",
            LINK,
            "--project",
            &pid,
            "--out",
            out,
        ];
        if let Some(t) = timeout {
            args.extend(["--timeout", t]);
        }
        client(&d, &args)
    };
    let out = into("ref-a", Some("1"));
    assert_eq!(out.status.code(), Some(2), "{}", text(&out));
    let out = into("ref-b", None);
    assert!(out.status.success(), "{}", text(&out));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(v["dir"].as_str().unwrap().ends_with("/ref-b"), "{v}");
    assert!(dir.join("ref-b/facts.json").is_file());
    assert_eq!(count(&runs, "run"), 2, "a download per folder");
}

#[test]
fn two_runs_of_one_link_at_once_download_it_once() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let tmp = tempfile::tempdir().unwrap();
    let (d, pid, dir, runs) = slow_daemon(tmp.path(), &ffmpeg, SLOW);
    let args = ["media", "reference", LINK, "--project", &pid];
    let (a, b) = std::thread::scope(|s| {
        let a = s.spawn(|| client(&d, &args));
        let b = s.spawn(|| client(&d, &args));
        (a.join().unwrap(), b.join().unwrap())
    });
    assert!(a.status.success(), "{}", text(&a));
    assert!(b.status.success(), "{}", text(&b));
    assert_eq!(count(&runs, "run"), 1);
    assert_eq!(
        files(&dir.join("reference")).len(),
        2,
        "the film and its folder"
    );
}

#[test]
fn a_film_removed_before_its_result_is_read_is_downloaded_again() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let tmp = tempfile::tempdir().unwrap();
    let (d, pid, dir, runs) = slow_daemon(tmp.path(), &ffmpeg, SLOW);
    let args = [
        "media",
        "reference",
        LINK,
        "--project",
        &pid,
        "--timeout",
        "1",
    ];
    let out = client(&d, &args);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out));
    until("the folder is written", || {
        dir.join("reference/Test_clip/facts.json").is_file()
    });
    std::fs::remove_file(dir.join("reference/Test_clip.mp4")).unwrap();
    let out = client(&d, &["media", "reference", LINK, "--project", &pid]);
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(count(&runs, "run"), 2);
    assert!(dir.join("reference/Test_clip.mp4").is_file());
}
