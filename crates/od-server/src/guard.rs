//! Request guards (spec 2.2): browser origin check and the optional API
//! token for non-loopback binds.
//!
//! - No `Origin` header (CLI, curl, same-origin GETs): allowed when `Host`
//!   is absent or names a loopback/LAN address, the bind host, a host from
//!   `OD_ALLOWED_ORIGINS`, or the request carries the API token. This stops
//!   DNS rebinding (`Host: evil.example`) from reading the API.
//! - `Origin: null` (sandboxed preview iframes): only `GET .../raw/...`,
//!   `GET .../preview/<scope>/...` and a Compare frame's
//!   `GET /api/runs/<id>/checkpoint/<side>/<scope>/...` (a turn's side) or
//!   `GET /api/runs/<id>/checkpoint/at/<point>/<scope>/...` (a point's).
//!   Their answer lets such a page read it
//!   cross-origin only when it is the app's frame of that project
//!   (`routes/raw.rs:frame_may_read`, [`is_project_page_referer`]).
//! - Any other origin must be loopback or private LAN on the daemon's port,
//!   or listed in `OD_ALLOWED_ORIGINS`.

use crate::error::ApiErr;
use crate::state::AppState;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, Method, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use base64::Engine;
use std::net::{IpAddr, SocketAddr};

/// Paths reachable without a token even on a non-loopback bind.
const OPEN_PATHS: [&str; 2] = ["/api/health", "/api/version"];

pub async fn origin_guard(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let origin = req
        .headers()
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    if origin.is_empty() {
        let cfg = &state.config;
        let host_ok = req.headers().get(header::HOST).is_none_or(|h| {
            h.to_str()
                .is_ok_and(|h| is_local_host_header(h, &cfg.host, &cfg.allowed_origins))
        });
        let token_ok = cfg
            .api_token
            .as_deref()
            .is_some_and(|t| has_token(req.headers(), t));
        return if host_ok || token_ok {
            next.run(req).await
        } else {
            ApiErr::forbidden("Host not allowed").into_response()
        };
    }
    if origin == "null" {
        return if req.method() == Method::GET && is_raw_path(req.uri().path()) {
            next.run(req).await
        } else {
            ApiErr::forbidden("Origin: null not allowed for this route").into_response()
        };
    }
    let host = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let cfg = &state.config;
    let allowed =
        is_allowed_browser_origin(&origin, host, &cfg.ports, &cfg.host, &cfg.allowed_origins)
            || (req.method() == Method::GET && is_portless_loopback_origin(&origin));
    if allowed {
        next.run(req).await
    } else {
        ApiErr::forbidden("Cross-origin requests are not allowed").into_response()
    }
}

/// Requires `OD_API_TOKEN` (Bearer, or Basic with the token as password)
/// from non-loopback peers when a token is configured.
pub async fn token_guard(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let Some(token) = state.config.api_token.as_deref() else {
        return next.run(req).await;
    };
    let peer_is_loopback = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .is_none_or(|ConnectInfo(addr)| addr.ip().is_loopback());
    if peer_is_loopback || OPEN_PATHS.contains(&req.uri().path()) || has_token(req.headers(), token)
    {
        return next.run(req).await;
    }
    // An agent calling back with its run's OD_TOOL_TOKEN, on its allowlist.
    if bearer(req.headers())
        .is_some_and(|t| state.runs.tokens.authorize(t, req.uri().path()).is_some())
    {
        return next.run(req).await;
    }
    ApiErr::new(
        axum::http::StatusCode::UNAUTHORIZED,
        od_contracts::ErrorCode::Unauthorized,
        "missing or invalid API token",
    )
    .into_response()
}

tokio::task_local! {
    /// The run whose agent sent the request being served, by its own tool
    /// token (`OD_TOOL_TOKEN`).
    static AGENT_RUN: Option<String>;
}

/// Marks the request a run's agent sent with its own tool token, valid for
/// the path (its project's routes, `/api/tools/*`): the store writes it
/// does are that turn's, not the app's (#525, [`agent_run`]). Never
/// refuses: a token gone (the run ended, another project's, none) only
/// leaves the request the app's, as before.
pub async fn agent_writes(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let run = bearer(req.headers())
        .filter(|t| t.starts_with("odt_"))
        .and_then(|t| state.runs.tokens.authorize(t, req.uri().path()))
        .map(|grant| grant.run_id);
    AGENT_RUN.scope(run, next.run(req)).await
}

/// The run [`agent_writes`] found for the request served now (`None`
/// outside one, or for the app's).
#[must_use]
pub fn agent_run() -> Option<String> {
    AGENT_RUN.try_with(Clone::clone).ok().flatten()
}

/// Runs `work` as a request of `run`'s agent: a media task its agent
/// submitted, done after the request was answered.
pub async fn as_agent_run<F: std::future::Future>(run: Option<String>, work: F) -> F::Output {
    AGENT_RUN.scope(run, work).await
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .map(str::trim)
}

fn has_token(headers: &HeaderMap, token: &str) -> bool {
    let Some(auth) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };
    if let Some(bearer) = auth.strip_prefix("Bearer ") {
        return constant_time_eq(bearer.trim().as_bytes(), token.as_bytes());
    }
    if let Some(basic) = auth.strip_prefix("Basic ") {
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(basic.trim())
            .ok()
            .and_then(|b| String::from_utf8(b).ok());
        if let Some((_, password)) = decoded.as_deref().and_then(|d| d.split_once(':')) {
            return constant_time_eq(password.as_bytes(), token.as_bytes());
        }
    }
    false
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn is_raw_path(path: &str) -> bool {
    let mut parts = path.trim_start_matches('/').splitn(5, '/');
    matches!(
        (parts.next(), parts.next(), parts.next(), parts.next(), parts.next()),
        (Some("api"), Some("projects"), Some(id), Some("raw" | "preview"), Some(rest)) if !id.is_empty() && !rest.is_empty()
    ) || is_compare_path(path)
}

/// `/api/runs/<id>/checkpoint/<before|after>/<scope>/<path>`: a file of a
/// turn's Compare frame (#602), under its scope; or
/// `/api/runs/<id>/checkpoint/at/<point>/<scope>/<path>`: a point's.
/// Not `…/checkpoint/file`, `/points` or `/compare`.
fn is_compare_path(path: &str) -> bool {
    let mut parts = path.trim_start_matches('/').splitn(7, '/');
    match (
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
    ) {
        (
            Some("api"),
            Some("runs"),
            Some(id),
            Some("checkpoint"),
            Some("before" | "after"),
            Some(scope),
            Some(rest),
        ) if !id.is_empty() && !scope.is_empty() && !rest.is_empty() => true,
        (
            Some("api"),
            Some("runs"),
            Some(id),
            Some("checkpoint"),
            Some("at"),
            Some(point),
            Some(more),
        ) if !id.is_empty() && !point.is_empty() => more
            .split_once('/')
            .is_some_and(|(scope, rest)| !scope.is_empty() && !rest.is_empty()),
        _ => false,
    }
}

fn is_portless_loopback_origin(origin: &str) -> bool {
    ["http://", "https://"].iter().any(|scheme| {
        origin
            .strip_prefix(scheme)
            .is_some_and(|host| matches!(host, "127.0.0.1" | "localhost" | "[::1]"))
    })
}

#[derive(Debug, PartialEq, Eq)]
struct HostPort {
    hostname: String,
    port: u16,
}

/// Parses `host[:port]` (IPv6 in brackets). `default_port` fills a missing port.
fn parse_host(raw: &str, default_port: u16) -> Option<HostPort> {
    let raw = raw.trim();
    if raw.is_empty() || raw.contains(['/', '?', '#', '@', ' ']) {
        return None;
    }
    let (hostname, port) = if let Some(rest) = raw.strip_prefix('[') {
        let (h, after) = rest.split_once(']')?;
        let port = match after.strip_prefix(':') {
            Some(p) => p.parse().ok()?,
            None if after.is_empty() => default_port,
            None => return None,
        };
        (format!("[{h}]"), port)
    } else {
        match raw.rsplit_once(':') {
            Some((h, p)) => (h.to_owned(), p.parse().ok()?),
            None => (raw.to_owned(), default_port),
        }
    };
    Some(HostPort {
        hostname: hostname.to_lowercase(),
        port,
    })
}

fn parse_origin(origin: &str) -> Option<(&'static str, HostPort)> {
    let (scheme, rest, default_port) = if let Some(rest) = origin.strip_prefix("http://") {
        ("http", rest, 80)
    } else {
        ("https", origin.strip_prefix("https://")?, 443)
    };
    Some((scheme, parse_host(rest, default_port)?))
}

fn is_private_ipv4(host: &str) -> bool {
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(v4)) => v4.is_private() || v4.is_link_local(),
        _ => false,
    }
}

fn is_loopback_or_private_lan(host: &str) -> bool {
    matches!(
        host,
        "localhost" | "127.0.0.1" | "::1" | "[::1]" | "0.0.0.0" | "::" | "[::]"
    ) || is_private_ipv4(host)
}

/// `Host` of an Origin-less request: a name only this machine or its LAN
/// would use for the daemon.
fn is_local_host_header(host_header: &str, bind_host: &str, extra: &[String]) -> bool {
    let Some(host) = parse_host(host_header, 80) else {
        return false;
    };
    is_loopback_or_private_lan(&host.hostname)
        || host.hostname == bind_host.to_lowercase()
        || extra
            .iter()
            .filter_map(|o| parse_origin(o))
            .any(|(_, o)| o.hostname == host.hostname)
}

/// `scheme://host[:port]` and the path of an absolute `http(s)` URL, as a
/// browser sends it in `Referer` (no fragment, no user info).
fn split_url(url: &str) -> Option<(&str, &str)> {
    let scheme_end = if url.starts_with("http://") {
        "http://".len()
    } else if url.starts_with("https://") {
        "https://".len()
    } else {
        return None;
    };
    let path_at = url[scheme_end..]
        .find(['/', '?', '#'])
        .map_or(url.len(), |i| scheme_end + i);
    Some(url.split_at(path_at))
}

/// Whether `Referer` is a page the app serves for project `id` in its
/// preview (`/api/projects/<id>/raw/…`, `/api/projects/<id>/preview/…`), on
/// an origin this guard lets in as the app's own. Browsers set `Referer`;
/// a page cannot. Project ids are URL-safe, so the path holds `id` as is.
pub(crate) fn is_project_page_referer(
    headers: &HeaderMap,
    id: &str,
    cfg: &crate::state::ServerConfig,
) -> bool {
    let Some((origin, path)) = headers
        .get(header::REFERER)
        .and_then(|v| v.to_str().ok())
        .and_then(split_url)
    else {
        return false;
    };
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    if id.is_empty()
        || !is_allowed_browser_origin(origin, host, &cfg.ports, &cfg.host, &cfg.allowed_origins)
    {
        return false;
    }
    path.strip_prefix("/api/projects/")
        .and_then(|rest| rest.strip_prefix(id))
        .is_some_and(|rest| rest.starts_with("/raw/") || rest.starts_with("/preview/"))
}

/// Port of the original `isAllowedBrowserOrigin`.
fn is_allowed_browser_origin(
    origin: &str,
    host_header: &str,
    ports: &[u16],
    bind_host: &str,
    extra: &[String],
) -> bool {
    if extra.iter().any(|o| o == origin) {
        return true;
    }
    let Some((_, parsed)) = parse_origin(origin) else {
        return false;
    };
    let Some(request_host) = parse_host(host_header, 80) else {
        return false;
    };
    let explicit = ports.iter().any(|p| {
        ["http", "https"].iter().any(|s| {
            ["127.0.0.1", "localhost", "[::1]", bind_host]
                .iter()
                .any(|h| origin == format!("{s}://{h}:{p}"))
        })
    });
    if explicit {
        return true;
    }
    ports.contains(&parsed.port)
        && parsed.hostname == request_host.hostname
        && is_loopback_or_private_lan(&parsed.hostname)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PORTS: [u16; 1] = [7456];

    fn allowed(origin: &str, host: &str) -> bool {
        is_allowed_browser_origin(origin, host, &PORTS, "127.0.0.1", &[])
    }

    #[test]
    fn loopback_and_lan_on_daemon_port() {
        assert!(allowed("http://127.0.0.1:7456", "127.0.0.1:7456"));
        assert!(allowed("http://localhost:7456", "localhost:7456"));
        assert!(allowed("http://[::1]:7456", "[::1]:7456"));
        assert!(allowed("http://192.168.1.5:7456", "192.168.1.5:7456"));
    }

    #[test]
    fn foreign_origins_rejected() {
        assert!(!allowed("https://evil.example", "127.0.0.1:7456"));
        assert!(!allowed("http://127.0.0.1:9999", "127.0.0.1:7456"));
        assert!(!allowed("http://192.168.1.5:7456", "127.0.0.1:7456"));
        assert!(!allowed("file://", "127.0.0.1:7456"));
        assert!(is_allowed_browser_origin(
            "https://evil.example",
            "x",
            &PORTS,
            "127.0.0.1",
            &["https://evil.example".to_owned()]
        ));
    }

    #[test]
    fn origin_less_host_check() {
        let extra = ["https://studio.example:8443".to_owned()];
        for host in ["127.0.0.1:7456", "localhost", "[::1]:1", "10.0.0.2:7456"] {
            assert!(is_local_host_header(host, "127.0.0.1", &[]), "{host}");
        }
        assert!(is_local_host_header("mybox:7456", "mybox", &[]));
        assert!(is_local_host_header(
            "studio.example:7456",
            "127.0.0.1",
            &extra
        ));
        for host in ["evil.example:7456", "localhost.evil.example", "", "a b"] {
            assert!(!is_local_host_header(host, "127.0.0.1", &extra), "{host}");
        }
    }

    #[test]
    fn raw_path_detection() {
        assert!(is_raw_path("/api/projects/p1/raw/index.html"));
        assert!(!is_raw_path("/api/projects/p1/files/index.html"));
        assert!(!is_raw_path("/api/projects/p1/raw/"));
        assert!(is_raw_path("/api/projects/p1/preview/scope1234/index.html"));
        assert!(!is_raw_path("/api/projects/p1/preview-url"));
        // A turn's Compare frame (#602): its files, never the JSON routes.
        assert!(is_raw_path(
            "/api/runs/r1/checkpoint/after/scope1234/index.html"
        ));
        assert!(is_raw_path(
            "/api/runs/r1/checkpoint/before/scope1234/a/b.css"
        ));
        assert!(is_raw_path(
            "/api/runs/r1/checkpoint/at/r0:after/scope1234/index.html"
        ));
        assert!(is_raw_path(
            "/api/runs/r1/checkpoint/at/r0%3Abefore/scope1234/a/b.css"
        ));
        for no in [
            "/api/runs/r1/checkpoint/points",
            "/api/runs/r1/checkpoint/compare",
            "/api/runs/r1/checkpoint/at/r0:after/scope1234/",
            "/api/runs/r1/checkpoint/at/r0:after/scope1234",
            "/api/runs/r1/checkpoint/at/r0:after//a.css",
            "/api/runs/r1/checkpoint/at//scope1234/a.css",
            "/api/runs/r1/checkpoint/file",
            "/api/runs/r1/checkpoint/diff",
            "/api/runs/r1/checkpoint",
            "/api/runs/r1/checkpoint/after/scope1234/",
            "/api/runs/r1/checkpoint/after/scope1234",
            "/api/runs/r1/checkpoint/sideways/scope1234/a.css",
            "/api/runs//checkpoint/after/scope1234/a.css",
            "/api/runs/r1/undo",
            "/api/runs/r1/keep",
            "/api/runs/r1/checkpoint/keep",
            "/api/runs/r1/checkpoint/after//a.css",
        ] {
            assert!(!is_raw_path(no), "{no}");
        }
    }

    #[test]
    fn basic_and_bearer_tokens() {
        let mut h = HeaderMap::new();
        h.insert(header::AUTHORIZATION, "Bearer s3cret".parse().unwrap());
        assert!(has_token(&h, "s3cret"));
        let basic = base64::engine::general_purpose::STANDARD.encode("od:s3cret");
        h.insert(
            header::AUTHORIZATION,
            format!("Basic {basic}").parse().unwrap(),
        );
        assert!(has_token(&h, "s3cret"));
        assert!(!has_token(&h, "other"));
    }

    /// A daemon on 7456 with `OD_WEB_PORT=5173` behind `https://studio.example`.
    fn proxied() -> crate::state::ServerConfig {
        crate::state::ServerConfig {
            host: "127.0.0.1".to_owned(),
            ports: vec![7456, 5173],
            api_token: None,
            allowed_origins: vec!["https://studio.example".to_owned()],
            resource_root: std::path::PathBuf::new(),
            daemon_url: None,
            mcp_daemon_url: true,
        }
    }

    fn referer_of(referer: &str, host: &str, id: &str) -> bool {
        let mut h = HeaderMap::new();
        h.insert(header::REFERER, referer.parse().unwrap());
        h.insert(header::HOST, host.parse().unwrap());
        is_project_page_referer(&h, id, &proxied())
    }

    #[test]
    fn a_project_page_referer_is_the_apps_frame_of_that_project() {
        let host = "127.0.0.1:7456";
        for (referer, ok) in [
            (
                "http://127.0.0.1:7456/api/projects/p/raw/a.html?bridge=1",
                true,
            ),
            (
                "http://127.0.0.1:7456/api/projects/p/preview/0123456789abcdef/a.html",
                true,
            ),
            ("http://[::1]:7456/api/projects/p/raw/a.html", true),
            ("http://localhost:5173/api/projects/p/raw/a.html", true),
            ("https://studio.example/api/projects/p/raw/a.html", true),
            (
                "https://studio.example:443/api/projects/p/raw/a.html",
                false,
            ),
            (
                "https://studio.example.evil/api/projects/p/raw/a.html",
                false,
            ),
            (
                "https://user@studio.example/api/projects/p/raw/a.html",
                false,
            ),
            ("http://127.0.0.1:7456/api/projects/q/raw/a.html", false),
            ("http://127.0.0.1:7456/api/projects/pq/raw/a.html", false),
            (
                "http://127.0.0.1:7456/api/projects/p/../q/raw/a.html",
                false,
            ),
            ("http://127.0.0.1:7456/api/projects/p%2Fraw/a.html", false),
            ("http://127.0.0.1:7456/api/projects/p/rawish/a.html", false),
            ("http://127.0.0.1:7456/api/projects/p/raw", false),
            ("http://127.0.0.1:7456?/api/projects/p/raw/a.html", false),
            ("http://127.0.0.1:7456", false),
            ("http://127.0.0.1:9999/api/projects/p/raw/a.html", false),
            ("http://evil.example:7456/api/projects/p/raw/a.html", false),
            ("file:///api/projects/p/raw/a.html", false),
            ("about:srcdoc", false),
            ("null", false),
        ] {
            assert_eq!(referer_of(referer, host, "p"), ok, "{referer}");
        }
        // A LAN address is the app only when the request asked that host.
        let lan = "http://192.168.1.5:7456/api/projects/p/raw/a.html";
        assert!(referer_of(lan, "192.168.1.5:7456", "p"));
        assert!(!referer_of(lan, "192.168.1.9:7456", "p"));
        assert!(!referer_of(
            "http://127.0.0.1:7456/api/projects//raw/a.html",
            host,
            ""
        ));
        assert!(!is_project_page_referer(&HeaderMap::new(), "p", &proxied()));
    }
}
