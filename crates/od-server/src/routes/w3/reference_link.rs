//! A reference video from a link the user pasted (`od media reference
//! <url>`): downloaded with yt-dlp, then broken down by [`super::reference`]
//! like an attached file. Only on that command: nothing here runs in the
//! background (decisions, General constraints).
//!
//! - [`parse_link`]: `http(s)` only; never this machine or its network
//!   (`localhost`, `127.*`, `10.*`, `192.168.*`, `169.254.*`, `::1`…), so an
//!   agent cannot use the command to read a service inside.
//! - [`find_ytdlp_with`]: `OD_YTDLP_PATH`, then an installed yt-dlp
//!   (Homebrew, `PATH`), then the copy Contour downloaded into
//!   `<data>/tools`; [`install_ytdlp`] downloads that copy from yt-dlp's
//!   GitHub release and runs it only when its SHA-256 is the one the
//!   release's `SHA2-256SUMS` lists.
//! - [`fetch`]: yt-dlp runs with its arguments as a list (no shell), through
//!   a [`Gate`] on loopback that checks the address of every connection it
//!   makes (after DNS and redirects), at most [`super::reference::MAX_BYTES`]
//!   and [`super::reference::MAX_SECONDS`], MP4 or WebM at most 720p; the
//!   film lands in the project as `reference/<title>.<mp4|webm>`.

use super::reference::{MAX_BYTES, MAX_SECONDS, Tools, check};
use reqwest::Url;
use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// yt-dlp to use instead of looking for one.
pub const YTDLP_PATH_ENV: &str = "OD_YTDLP_PATH";
/// The releases page yt-dlp is downloaded from (tests point it at a local
/// server): `<it>/latest` redirects to `<it>/tag/<tag>`, files are at
/// `<it>/download/<tag>/<name>`.
pub const YTDLP_RELEASES_ENV: &str = "OD_YTDLP_RELEASES_URL";
/// `0`: do not look for an installed yt-dlp (Homebrew, `PATH`); tests of
/// the download on a machine that has one.
pub const YTDLP_SYSTEM_ENV: &str = "OD_YTDLP_SYSTEM";
/// yt-dlp's official releases.
pub const RELEASES_URL: &str = "https://github.com/yt-dlp/yt-dlp/releases";
/// Folder of `<data>` the downloaded yt-dlp goes in.
pub const TOOLS_DIR: &str = "tools";
/// Largest yt-dlp build downloaded (they are about 35 MB).
const MAX_TOOL_BYTES: u64 = 150 * 1024 * 1024;
/// How long one download may run before it is stopped.
pub const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(600);
/// Highest picture downloaded, in pixels.
const MAX_HEIGHT: u32 = 720;

/// What the agent does after any failure here.
const ASK_FOR_FILE: &str = "Ask the user for the video file itself (at most 200 MB and 180 s), attach it to the project, then run the command on that file.";

fn exe(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    }
}

/// Whether `raw` is an `http://` or `https://` link (any case).
#[must_use]
pub fn is_link(raw: &str) -> bool {
    let raw = raw.trim();
    ["http://", "https://"].iter().any(|s| {
        raw.get(..s.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(s))
    })
}

/// `raw` as a link Contour may download from.
///
/// # Errors
/// Not `http(s)`, no host, or a host on this machine or its network.
pub fn parse_link(raw: &str) -> Result<Url, String> {
    let raw = raw.trim();
    let url = Url::parse(raw)
        .map_err(|_| format!("{raw} is not a link Contour can read. {ASK_FOR_FILE}"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(format!(
            "{raw} is not an http(s) link: Contour downloads videos from http:// and https:// links only. {ASK_FOR_FILE}"
        ));
    }
    let inside = || {
        format!(
            "{raw} points to this machine or its local network; Contour downloads reference videos from the internet only. {ASK_FOR_FILE}"
        )
    };
    let host = url.host_str().unwrap_or_default();
    if host.is_empty() {
        return Err(format!("{raw} has no host. {ASK_FOR_FILE}"));
    }
    // An address is written normalised (`127.1`, `0x7f.1` and `2130706433`
    // are `127.0.0.1`), an IPv6 one in brackets.
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    let internal = match bare.parse::<IpAddr>() {
        Ok(ip) => is_internal(ip),
        Err(_) => {
            let d = bare.trim_end_matches('.').to_ascii_lowercase();
            d == "localhost" || d.ends_with(".localhost")
        }
    };
    if internal {
        return Err(inside());
    }
    Ok(url)
}

/// Whether `ip` is this machine, its local network, or no internet address:
/// loopback, private, link-local (`169.254.*`, `fe80::`), shared (CGNAT),
/// unique local (`fc00::/7`), unspecified, broadcast, multicast, reserved,
/// and an IPv4 address written inside an IPv6 one (`::ffff:127.0.0.1`).
#[must_use]
pub fn is_internal(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => internal_v4(v4),
        IpAddr::V6(v6) => internal_v6(v6),
    }
}

fn internal_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_multicast()
        || a == 0
        || a >= 240
        // Shared address space (carrier-grade NAT), 100.64.0.0/10.
        || (a == 100 && (64..128).contains(&b))
        // IETF protocol assignments, 192.0.0.0/24.
        || (a == 192 && b == 0 && c == 0)
        // Benchmarking, 198.18.0.0/15.
        || (a == 198 && (b == 18 || b == 19))
}

fn internal_v6(ip: Ipv6Addr) -> bool {
    let s = ip.segments();
    if ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() {
        return true;
    }
    // `::a.b.c.d` and `::ffff:a.b.c.d`: the IPv4 address it carries.
    if let Some(v4) = ip.to_ipv4() {
        return internal_v4(v4);
    }
    // NAT64 (64:ff9b::/96) carries one too.
    if s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
        let [a, b] = s[6].to_be_bytes();
        let [c, d] = s[7].to_be_bytes();
        return internal_v4(Ipv4Addr::new(a, b, c, d));
    }
    // Unique local fc00::/7, link-local fe80::/10, site-local fec0::/10.
    (s[0] & 0xfe00) == 0xfc00 || (s[0] & 0xffc0) == 0xfe80 || (s[0] & 0xffc0) == 0xfec0
}

/// The addresses `host:port` resolves to, every one an internet address.
///
/// # Errors
/// Not resolved (no network, or no such host); any address internal.
fn resolve_public(
    host: &str,
    port: u16,
    allow: fn(IpAddr) -> bool,
) -> Result<Vec<SocketAddr>, Resolve> {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let addrs: Vec<SocketAddr> = (host, port)
        .to_socket_addrs()
        .map_err(|e| Resolve::NotFound(e.to_string()))?
        .collect();
    if addrs.is_empty() {
        return Err(Resolve::NotFound("no address".into()));
    }
    if addrs.iter().any(|a| !allow(a.ip())) {
        return Err(Resolve::Internal);
    }
    Ok(addrs)
}

#[derive(Debug)]
enum Resolve {
    NotFound(String),
    Internal,
}

fn public(ip: IpAddr) -> bool {
    !is_internal(ip)
}

// ---------------------------------------------------------------------------
// Finding and installing yt-dlp

/// [`find_ytdlp_with`] from the environment: `OD_YTDLP_PATH`, then
/// Homebrew's and the system's folders and `PATH` (unless
/// `OD_YTDLP_SYSTEM=0`), then `<data>/tools`.
///
/// # Errors
/// `OD_YTDLP_PATH` names no file.
pub fn find_ytdlp(data: &Path) -> Result<Option<PathBuf>, String> {
    let system = std::env::var_os(YTDLP_SYSTEM_ENV).is_none_or(|v| v != "0");
    let dirs: Vec<PathBuf> = if system {
        // A desktop app's PATH has no Homebrew: its folders come first.
        ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"]
            .iter()
            .map(PathBuf::from)
            .chain(
                std::env::var_os("PATH")
                    .iter()
                    .flat_map(std::env::split_paths),
            )
            .collect()
    } else {
        Vec::new()
    };
    find_ytdlp_with(
        std::env::var_os(YTDLP_PATH_ENV),
        &dirs,
        &data.join(TOOLS_DIR),
    )
}

/// The yt-dlp to run: `configured` (`OD_YTDLP_PATH`), else the first one
/// in `dirs` (an installed one), else the one Contour downloaded into
/// `tools`; `None` when there is none.
///
/// # Errors
/// `configured` names no file: said, never passed over for another.
pub fn find_ytdlp_with(
    configured: Option<OsString>,
    dirs: &[PathBuf],
    tools: &Path,
) -> Result<Option<PathBuf>, String> {
    if let Some(p) = configured.filter(|v| !v.is_empty()) {
        let p = PathBuf::from(p);
        return if p.is_file() {
            Ok(Some(p))
        } else {
            Err(format!(
                "{YTDLP_PATH_ENV} points to {}, which does not exist. Fix or unset it, then run the command again.",
                p.display()
            ))
        };
    }
    let name = exe("yt-dlp");
    if let Some(found) = dirs.iter().map(|d| d.join(&name)).find(|p| p.is_file()) {
        return Ok(Some(found));
    }
    let own = tools.join(&name);
    Ok(own.is_file().then_some(own))
}

/// The release file of yt-dlp for `os` and `arch` (`std::env::consts`).
#[must_use]
pub fn asset_name(os: &str, arch: &str) -> Option<&'static str> {
    Some(match (os, arch) {
        // One universal build for Intel and Apple silicon.
        ("macos", _) => "yt-dlp_macos",
        ("linux", "x86_64") => "yt-dlp_linux",
        ("linux", "aarch64") => "yt-dlp_linux_aarch64",
        ("windows", "x86_64") => "yt-dlp.exe",
        ("windows", "aarch64") => "yt-dlp_arm64.exe",
        ("windows", "x86") => "yt-dlp_x86.exe",
        _ => return None,
    })
}

fn http() -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .user_agent(concat!("contour/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(300))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.to_string())
}

/// A failed request to the releases, as the user should read it.
fn release_err(e: &reqwest::Error) -> String {
    if e.is_connect() || e.is_timeout() {
        format!(
            "Contour needs yt-dlp to download the video and could not reach GitHub Releases to get it: no network connection, or GitHub is not answering ({e}). {ASK_FOR_FILE}"
        )
    } else {
        format!("Contour could not download yt-dlp from GitHub Releases: {e}. {ASK_FOR_FILE}")
    }
}

/// GET `url`, following at most a few redirects by hand (the client follows
/// none, so `latest` can be read as a tag).
fn get(
    client: &reqwest::blocking::Client,
    url: &str,
) -> Result<reqwest::blocking::Response, String> {
    let mut url = Url::parse(url).map_err(|e| format!("{url}: {e}"))?;
    for _ in 0..5 {
        let res = client
            .get(url.clone())
            .send()
            .map_err(|e| release_err(&e))?;
        if !res.status().is_redirection() {
            return res.error_for_status().map_err(|e| release_err(&e));
        }
        let to = res
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| format!("{url} redirects nowhere"))?;
        url = url.join(to).map_err(|e| format!("{url}: {e}"))?;
    }
    Err(format!("{url}: too many redirects"))
}

/// The tag `<releases>/latest` redirects to.
fn latest_tag(client: &reqwest::blocking::Client, releases: &str) -> Result<String, String> {
    let url = format!("{releases}/latest");
    let res = client.get(&url).send().map_err(|e| release_err(&e))?;
    let to = res
        .headers()
        .get(reqwest::header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let tag = to.rsplit_once("/tag/").map(|(_, t)| t).unwrap_or_default();
    if tag.is_empty()
        || !tag
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        return Err(format!(
            "Contour could not find the latest yt-dlp release at {url} (answer {}). {ASK_FOR_FILE}",
            res.status()
        ));
    }
    Ok(tag.to_owned())
}

/// The SHA-256 `sums` (a `SHA2-256SUMS` file: `<hex>  <name>` per line)
/// lists for `name`.
#[must_use]
pub fn listed_sha256(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|l| {
        let (hash, file) = l.trim().split_once(char::is_whitespace)?;
        let file = file.trim().trim_start_matches('*');
        (file == name && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| hash.to_ascii_lowercase())
    })
}

fn sha256_of(path: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex::encode(h.finalize()))
}

/// Downloads yt-dlp's build for this machine from the latest release at
/// `releases` into `tools`, and returns it once its SHA-256 is the one the
/// release's `SHA2-256SUMS` lists. Any other file is removed, never run.
///
/// # Errors
/// No build for this machine, no network, the checksum not listed or not
/// matching, I/O.
pub fn install_ytdlp(tools: &Path, releases: &str) -> Result<PathBuf, String> {
    let asset = asset_name(std::env::consts::OS, std::env::consts::ARCH).ok_or_else(|| {
        format!(
            "yt-dlp has no build for {} {}; install it yourself (https://github.com/yt-dlp/yt-dlp) or set {YTDLP_PATH_ENV}. {ASK_FOR_FILE}",
            std::env::consts::OS,
            std::env::consts::ARCH
        )
    })?;
    install_asset(tools, releases.trim_end_matches('/'), asset)
}

/// [`install_ytdlp`] for the release file `asset`.
fn install_asset(tools: &Path, releases: &str, asset: &str) -> Result<PathBuf, String> {
    let client = http()?;
    let tag = latest_tag(&client, releases)?;
    let base = format!("{releases}/download/{tag}");
    let sums = get(&client, &format!("{base}/SHA2-256SUMS"))?
        .text()
        .map_err(|e| release_err(&e))?;
    let want = listed_sha256(&sums, asset).ok_or_else(|| {
        format!("yt-dlp {tag}: SHA2-256SUMS lists no checksum for {asset}, so Contour did not install it. {ASK_FOR_FILE}")
    })?;
    let io = |e: std::io::Error| format!("cannot write {}: {e}", tools.display());
    std::fs::create_dir_all(tools).map_err(io)?;
    let part = tools.join(format!(
        ".yt-dlp-{}.part",
        od_content::nofollow::random_tag()
    ));
    // Made new: a file or a link planted at the name is never written.
    let mut file = od_content::nofollow::new_file(&part).map_err(io)?;
    let written = (|| {
        let mut res = get(&client, &format!("{base}/{asset}"))?;
        let n = std::io::copy(&mut (&mut res).take(MAX_TOOL_BYTES + 1), &mut file)
            .map_err(|e| format!("cannot download yt-dlp: {e}. {ASK_FOR_FILE}"))?;
        if n > MAX_TOOL_BYTES {
            return Err(format!(
                "the yt-dlp build at {base}/{asset} is larger than {} MB; Contour did not install it. {ASK_FOR_FILE}",
                MAX_TOOL_BYTES / (1024 * 1024)
            ));
        }
        file.flush().map_err(io)?;
        file.sync_all().map_err(io)?;
        // The bytes on disk, the ones that would run.
        let got = sha256_of(&part).map_err(io)?;
        if got != want {
            return Err(format!(
                "the yt-dlp build downloaded from {base}/{asset} has SHA-256 {got}, not the {want} its release lists; Contour removed it and did not run it. Run the command again. If it repeats: {ASK_FOR_FILE}"
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            file.set_permissions(std::fs::Permissions::from_mode(0o755))
                .map_err(io)?;
        }
        Ok(())
    })();
    drop(file);
    let dest = tools.join(exe("yt-dlp"));
    let placed = written.and_then(|()| std::fs::rename(&part, &dest).map_err(io));
    if placed.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    placed.map(|()| dest)
}

// ---------------------------------------------------------------------------
// The gate: a proxy on loopback that lets yt-dlp reach internet addresses only

/// An HTTP proxy on `127.0.0.1` for one download. Each connection it makes
/// (a `CONNECT` tunnel, or a plain `GET http://…`) goes to an address it
/// resolved and checked itself, so neither a redirect, a link inside a page
/// nor a DNS answer changed since reaches this machine or its network.
pub struct Gate {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// The reason line of the gate's refusal, which yt-dlp prints.
pub const GATE_REFUSAL: &str = "Address blocked by Contour";

impl Gate {
    /// Listens on a free loopback port; connects only where `allow` says.
    ///
    /// # Errors
    /// The port cannot be opened.
    pub fn start(allow: fn(IpAddr) -> bool) -> std::io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let addr = listener.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = std::thread::Builder::new()
            .name("od-reference-gate".into())
            .spawn(move || {
                for conn in listener.incoming() {
                    if stopped.load(Ordering::SeqCst) {
                        break;
                    }
                    let Ok(conn) = conn else { continue };
                    let _ = std::thread::Builder::new()
                        .name("od-reference-gate-conn".into())
                        .spawn(move || {
                            let _ = serve(conn, allow);
                        });
                }
            })?;
        Ok(Self {
            addr,
            stop,
            thread: Some(thread),
        })
    }

    /// `http://127.0.0.1:<port>`, for `--proxy`.
    #[must_use]
    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }
}

impl Drop for Gate {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wakes the accept loop so it sees `stop`.
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_secs(1));
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Reads the request head (to the blank line), at most 32 KB.
fn read_head(conn: &TcpStream) -> std::io::Result<(Vec<String>, Vec<u8>)> {
    let mut reader = BufReader::new(conn.try_clone()?);
    let mut lines = Vec::new();
    let mut size = 0;
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line)?;
        size += n;
        if n == 0 || size > 32 * 1024 {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        let line = line.trim_end_matches(['\r', '\n']).to_owned();
        if line.is_empty() {
            break;
        }
        lines.push(line);
    }
    // What the client sent past the head (a request body), passed on.
    let rest = reader.buffer().to_vec();
    Ok((lines, rest))
}

fn refuse(mut conn: &TcpStream, status: &str) {
    let _ = write!(
        conn,
        "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
}

/// One client connection of the [`Gate`].
fn serve(conn: TcpStream, allow: fn(IpAddr) -> bool) -> std::io::Result<()> {
    conn.set_read_timeout(Some(Duration::from_secs(30)))?;
    let (head, rest) = read_head(&conn)?;
    let mut first = head
        .first()
        .map(String::as_str)
        .unwrap_or_default()
        .split(' ');
    let (method, target) = (
        first.next().unwrap_or_default(),
        first.next().unwrap_or_default(),
    );
    let (host, port, tunnel) = if method.eq_ignore_ascii_case("CONNECT") {
        let Some((h, p)) = target.rsplit_once(':') else {
            refuse(&conn, "400 Bad Request");
            return Ok(());
        };
        let Ok(p) = p.parse::<u16>() else {
            refuse(&conn, "400 Bad Request");
            return Ok(());
        };
        (h.to_owned(), p, true)
    } else {
        let Some((h, p)) = Url::parse(target)
            .ok()
            .filter(|u| u.scheme() == "http")
            .and_then(|u| Some((u.host_str()?.to_owned(), u.port_or_known_default()?)))
        else {
            refuse(&conn, "400 Bad Request");
            return Ok(());
        };
        (h, p, false)
    };
    let addrs = match resolve_public(&host, port, allow) {
        Ok(a) => a,
        Err(Resolve::Internal) => {
            refuse(&conn, &format!("403 {GATE_REFUSAL}"));
            return Ok(());
        }
        Err(Resolve::NotFound(_)) => {
            refuse(&conn, "502 Cannot resolve host");
            return Ok(());
        }
    };
    // The address checked, never the name again.
    let Some(upstream) = addrs
        .iter()
        .find_map(|a| TcpStream::connect_timeout(a, Duration::from_secs(15)).ok())
    else {
        refuse(&conn, "502 Cannot connect");
        return Ok(());
    };
    conn.set_read_timeout(None)?;
    let mut up = upstream.try_clone()?;
    if tunnel {
        (&conn).write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")?;
    } else {
        // One request per connection: a next one could name another host.
        let mut out = String::new();
        for l in &head {
            let name = l.split(':').next().unwrap_or_default().trim();
            if name.eq_ignore_ascii_case("connection")
                || name.eq_ignore_ascii_case("proxy-connection")
            {
                continue;
            }
            out.push_str(l);
            out.push_str("\r\n");
        }
        out.push_str("Connection: close\r\n\r\n");
        up.write_all(out.as_bytes())?;
    }
    up.write_all(&rest)?;
    let (mut c_in, mut c_out) = (conn.try_clone()?, conn);
    let mut u_out = upstream;
    let back = std::thread::Builder::new()
        .name("od-reference-gate-back".into())
        .spawn(move || {
            let _ = std::io::copy(&mut u_out, &mut c_out);
            let _ = c_out.shutdown(std::net::Shutdown::Write);
        })?;
    let _ = std::io::copy(&mut c_in, &mut up);
    let _ = up.shutdown(std::net::Shutdown::Write);
    let _ = back.join();
    Ok(())
}

// ---------------------------------------------------------------------------
// Downloading

/// yt-dlp's format choice: MP4 (H.264 video with M4A sound, or one file),
/// else WebM, at most [`MAX_HEIGHT`] high; each pair in one container, so
/// nothing is merged into MKV.
fn format_choice() -> String {
    let h = MAX_HEIGHT;
    format!(
        "bv*[height<={h}][ext=mp4]+ba[ext=m4a]/b[height<={h}][ext=mp4]/bv*[height<={h}][ext=webm]+ba[ext=webm]/b[height<={h}][ext=webm]"
    )
}

/// yt-dlp's arguments for `url` into `dir`, through `proxy`.
fn ytdlp_args(url: &str, dir: &Path, ffmpeg: &Path, proxy: &str) -> Vec<OsString> {
    let mut a: Vec<OsString> = [
        "--ignore-config",
        "--no-cache-dir",
        "--no-playlist",
        "--playlist-items",
        "1",
        "--no-progress",
        "--no-color",
        "--restrict-filenames",
        "--no-mtime",
        "--socket-timeout",
        "30",
        "--max-filesize",
        "200M",
        "--match-filter",
        // `<=?`: a site that gives no length passes; the film is measured
        // after the download.
        "duration <=? 180 & !is_live",
        "-f",
    ]
    .iter()
    .map(OsString::from)
    .collect();
    a.push(format_choice().into());
    a.push("--proxy".into());
    a.push(proxy.into());
    a.push("--ffmpeg-location".into());
    a.push(ffmpeg.into());
    a.push("-P".into());
    a.push(dir.into());
    a.push("-o".into());
    a.push("%(title).60B.%(ext)s".into());
    // Never read as an option, whatever it starts with.
    a.push("--".into());
    a.push(url.into());
    a
}

/// Bytes in the files directly in `dir`.
fn dir_bytes(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.metadata().ok())
        .filter(std::fs::Metadata::is_file)
        .map(|m| m.len())
        .sum()
}

/// The film yt-dlp wrote in `dir`: the largest `.mp4` or `.webm`.
fn downloaded(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| {
            let p = e.path();
            p.extension()
                .and_then(|x| x.to_str())
                .is_some_and(|x| x.eq_ignore_ascii_case("mp4") || x.eq_ignore_ascii_case("webm"))
        })
        .filter_map(|e| Some((e.metadata().ok()?.len(), e.path())))
        .max_by_key(|(n, _)| *n)
        .map(|(_, p)| p)
}

/// Stops `child` and, on unix, what it started (yt-dlp runs ffmpeg).
fn stop(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        if let Ok(pid) = i32::try_from(child.id()) {
            let _ = nix::sys::signal::killpg(
                nix::unistd::Pid::from_raw(pid),
                nix::sys::signal::Signal::SIGKILL,
            );
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Why yt-dlp wrote no film, from what it printed (`log`: stdout and
/// stderr; it says a filter or the size limit stopped it on stdout).
#[must_use]
pub fn why_not(url: &str, log: &str) -> String {
    let has = |s: &str| log.contains(s);
    let lower = log.to_ascii_lowercase();
    let reason = if has(GATE_REFUSAL) {
        format!(
            "{url} sent the download to an address on this machine or its local network, which Contour refuses."
        )
    } else if has("does not pass filter") {
        format!(
            "the video at {url} is longer than {MAX_SECONDS:.0} s, or a live stream; reference videos can be at most {MAX_SECONDS:.0} s."
        )
    } else if has("larger than max-filesize") {
        format!(
            "the video at {url} is larger than {} MB, the most a reference video can be.",
            MAX_BYTES / (1024 * 1024)
        )
    } else if has("Requested format is not available") {
        format!("{url} has no MP4 or WebM version at most {MAX_HEIGHT}p.")
    } else if [
        "nodename nor servname",
        "name or service not known",
        "temporary failure in name resolution",
        "network is unreachable",
        "no route to host",
        "getaddrinfo failed",
        "cannot resolve host",
        "connection refused",
        "timed out",
    ]
    .iter()
    .any(|s| lower.contains(s))
    {
        format!(
            "Contour could not reach {url}: no network connection, or the site is not answering."
        )
    } else {
        let last = log
            .lines()
            .rev()
            .find(|l| l.starts_with("ERROR:"))
            .or_else(|| log.lines().rev().find(|l| !l.trim().is_empty()))
            .unwrap_or("yt-dlp wrote no video")
            .trim_start_matches("ERROR:")
            .trim()
            .trim_end_matches('.');
        format!("Contour could not download a video from {url}: {last}.")
    };
    format!("{reason} {ASK_FOR_FILE}")
}

/// Runs `ytdlp` for `url` into the empty folder `dir`, for at most
/// `timeout`; the film it wrote.
///
/// # Errors
/// [`why_not`]: yt-dlp failed or wrote no film; ran too long; wrote more
/// than [`MAX_BYTES`]; wrote something else than MP4 or WebM.
pub fn download(
    ytdlp: &Path,
    ffmpeg: &Path,
    url: &str,
    dir: &Path,
    logs: &Path,
    timeout: Duration,
) -> Result<PathBuf, String> {
    let gate = Gate::start(public).map_err(|e| format!("cannot start the download: {e}"))?;
    let out_log = logs.join("stdout.txt");
    let err_log = logs.join("stderr.txt");
    let io = |e: std::io::Error| format!("cannot start yt-dlp ({}): {e}", ytdlp.display());
    let mut cmd = Command::new(ytdlp);
    cmd.args(ytdlp_args(url, dir, ffmpeg, &gate.url()))
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(std::fs::File::create(&out_log).map_err(io)?)
        .stderr(std::fs::File::create(&err_log).map_err(io)?);
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let mut child = cmd.spawn().map_err(io)?;
    let started = Instant::now();
    // A little over the film: sound and picture land as two files first.
    let most = MAX_BYTES + MAX_BYTES / 4;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => {}
            Err(e) => {
                stop(&mut child);
                return Err(io(e));
            }
        }
        if started.elapsed() > timeout {
            stop(&mut child);
            return Err(format!(
                "the download from {url} took more than {} minutes and was stopped. {ASK_FOR_FILE}",
                timeout.as_secs() / 60
            ));
        }
        if dir_bytes(dir) > most {
            stop(&mut child);
            return Err(why_not(url, "larger than max-filesize"));
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    drop(gate);
    let log = format!(
        "{}\n{}",
        std::fs::read_to_string(&out_log).unwrap_or_default(),
        std::fs::read_to_string(&err_log).unwrap_or_default()
    );
    // 101: stopped by a download limit after the film was written.
    let ok = status.success() || status.code() == Some(101);
    match downloaded(dir) {
        Some(film) if ok => Ok(film),
        _ => {
            if ok && log.trim().is_empty() {
                return Err(why_not(url, "yt-dlp wrote no video"));
            }
            Err(why_not(url, &log))
        }
    }
}

/// A film downloaded into the project.
#[derive(Debug, Clone)]
pub struct Fetched {
    /// Where it is on disk.
    pub path: PathBuf,
    /// Its project path (`reference/<title>.<ext>`).
    pub rel: String,
}

/// Downloads the film at `link` and saves it in `base` (the project, or the
/// working folder) as `reference/<title>.<mp4|webm>`, once [`check`] passes
/// (at most 200 MB and 180 s, a readable video). yt-dlp is found or
/// installed in `<data>/tools` ([`find_ytdlp`], [`install_ytdlp`]).
///
/// # Errors
/// What went wrong, in words the user acts on, ending with asking for the
/// file ([`ASK_FOR_FILE`]).
pub fn fetch(link: &str, base: &Path, data: &Path, tools: &Tools) -> Result<Fetched, String> {
    let url = parse_link(link)?;
    let host = url.host_str().unwrap_or_default().to_owned();
    let port = url.port_or_known_default().unwrap_or(443);
    match resolve_public(&host, port, public) {
        Ok(_) => {}
        Err(Resolve::Internal) => {
            return Err(format!(
                "{link} points to this machine or its local network; Contour downloads reference videos from the internet only. {ASK_FOR_FILE}"
            ));
        }
        Err(Resolve::NotFound(e)) => {
            return Err(format!(
                "Contour could not reach {host}: no network connection, or no such site ({e}). {ASK_FOR_FILE}"
            ));
        }
    }
    let ytdlp = match find_ytdlp(data)? {
        Some(p) => p,
        None => {
            let releases = std::env::var(YTDLP_RELEASES_ENV)
                .ok()
                .filter(|u| !u.trim().is_empty())
                .unwrap_or_else(|| RELEASES_URL.to_owned());
            install_ytdlp(&data.join(TOOLS_DIR), &releases)?
        }
    };
    let work = tempfile::Builder::new()
        .prefix("od-reference-")
        .tempdir()
        .map_err(|e| format!("cannot make a temp folder: {e}"))?;
    let (dir, logs) = (work.path().join("film"), work.path().join("logs"));
    for d in [&dir, &logs] {
        std::fs::create_dir(d).map_err(|e| format!("cannot make a temp folder: {e}"))?;
    }
    let film = download(
        &ytdlp,
        &tools.ffmpeg,
        url.as_str(),
        &dir,
        &logs,
        DOWNLOAD_TIMEOUT,
    )?;
    check(tools, &film).map_err(|e| {
        let name = film
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        format!(
            "{} {ASK_FOR_FILE}",
            e.replace(
                &film.display().to_string(),
                &format!("The video at {link} ({name})")
            )
        )
    })?;
    save(&film, base)
}

/// Copies `film` into `base/reference/` under its own name, or `-2`… when
/// that is taken: never over a file there.
fn save(film: &Path, base: &Path) -> Result<Fetched, String> {
    let ext = film
        .extension()
        .and_then(|x| x.to_str())
        .unwrap_or("mp4")
        .to_ascii_lowercase();
    let stem: String = film
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let stem = stem.trim_matches(['-', '_']);
    let stem = if stem.is_empty() { "video" } else { stem };
    let folder = base.join("reference");
    let io = |e: std::io::Error| format!("cannot write {}: {e}", folder.display());
    std::fs::create_dir_all(&folder).map_err(io)?;
    for n in 1..100 {
        let name = if n == 1 {
            format!("{stem}.{ext}")
        } else {
            format!("{stem}-{n}.{ext}")
        };
        let path = folder.join(&name);
        let mut dest = match od_content::nofollow::new_file(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(io(e)),
        };
        let copied = std::fs::File::open(film)
            .and_then(|mut src| std::io::copy(&mut src, &mut dest))
            .and_then(|_| dest.sync_all());
        if let Err(e) = copied {
            drop(dest);
            let _ = std::fs::remove_file(&path);
            return Err(io(e));
        }
        return Ok(Fetched {
            path,
            rel: format!("reference/{name}"),
        });
    }
    Err(format!(
        "no free name under {} for {stem}.{ext}",
        folder.display()
    ))
}

#[cfg(test)]
#[path = "reference_link_tests.rs"]
mod tests;
