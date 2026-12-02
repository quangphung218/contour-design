//! Property of the origin check (`src/guard.rs:origin_guard`, spec 2.2;
//! class P2 of the fix history): requests with an `Origin` and a `Host`
//! drawn from their parts (scheme; a loopback name in any case, `[::1]`,
//! `0.0.0.0`, a LAN or public address, a name that only starts like
//! `localhost`, user info, a host listed in `allowed_origins`; a port of
//! the daemon, another, none) through the real router. A request is let in
//! exactly when the rule written out here from its parts says so:
//!
//! - no `Origin` (or an empty one): `Host` absent, or a name of this
//!   machine or its LAN, the bind host, or a host of `allowed_origins`;
//! - `Origin: null`: a `GET` of a `raw` or `preview` page only;
//! - another `Origin`: listed in `allowed_origins`; else `http(s)` only,
//!   with a `Host` that parses, and `scheme://<loopback>:<daemon port>`
//!   spelled exactly, or a loopback or LAN name on a daemon port that is
//!   the `Host`'s own name (case folded); a `GET` from a loopback origin
//!   with no port too.
//!
//! So an origin out of this machine and its LAN, not listed, is never let
//! in, whatever its `Host` (DNS rebinding, a page on another site).

#![allow(clippy::unwrap_used, clippy::panic)] // a test fails loudly by design

use crate::common;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use od_server::router;
use proptest::prelude::*;
use std::sync::Arc;
use tower::ServiceExt;

/// The daemon's ports (its own, `OD_WEB_PORT`'s) and its listed origin.
const PORTS: [u16; 2] = [7456, 5173];
const LISTED: &str = "https://studio.example";

/// A host name or address, as a browser writes it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Host {
    /// `127.0.0.1` (the bind host too).
    Loop4,
    /// `localhost`, as cased.
    LoopName(String),
    /// `[::1]`.
    Loop6,
    /// `0.0.0.0` or `[::]`.
    Any(&'static str),
    /// A private or link-local IPv4 address.
    Lan(&'static str),
    /// A public address, or a name outside.
    Outside(&'static str),
    /// `studio.example`: the host of the listed origin.
    Listed,
    /// `127.0.0.1@evil.example`: user info, which no origin has.
    UserInfo,
}

impl Host {
    fn text(&self) -> String {
        match self {
            Self::Loop4 => "127.0.0.1".to_owned(),
            Self::LoopName(s) => s.clone(),
            Self::Loop6 => "[::1]".to_owned(),
            Self::Any(s) | Self::Lan(s) | Self::Outside(s) => (*s).to_owned(),
            Self::Listed => "studio.example".to_owned(),
            Self::UserInfo => "127.0.0.1@evil.example".to_owned(),
        }
    }

    /// The name a check compares (lowercase).
    fn name(&self) -> String {
        self.text().to_lowercase()
    }

    /// This machine or its LAN.
    fn local(&self) -> bool {
        matches!(
            self,
            Self::Loop4 | Self::LoopName(_) | Self::Loop6 | Self::Any(_) | Self::Lan(_)
        )
    }

    /// A loopback name spelled as the daemon spells its own origin.
    fn exact_loopback(&self) -> bool {
        match self {
            Self::Loop4 | Self::Loop6 => true,
            Self::LoopName(s) => s == "localhost",
            _ => false,
        }
    }

    /// Whether `Host: <this>[:port]` parses (no `@`).
    fn parses(&self) -> bool {
        !matches!(self, Self::UserInfo)
    }
}

fn host() -> impl Strategy<Value = Host> {
    prop_oneof![
        2 => Just(Host::Loop4),
        2 => prop::sample::select(vec!["localhost", "LOCALHOST", "LocalHost", "localhosT"])
            .prop_map(|s| Host::LoopName(s.to_owned())),
        1 => Just(Host::Loop6),
        1 => prop::sample::select(vec!["0.0.0.0", "[::]"]).prop_map(Host::Any),
        2 => prop::sample::select(vec!["10.0.0.2", "172.16.5.4", "192.168.1.5", "169.254.1.1"])
            .prop_map(Host::Lan),
        3 => prop::sample::select(vec![
            "evil.example",
            "localhost.evil.example",
            "127.0.0.1.evil.example",
            "8.8.8.8",
            "172.32.0.1",
            "11.0.0.1",
            "[2001:db8::1]",
        ])
        .prop_map(Host::Outside),
        1 => Just(Host::Listed),
        1 => Just(Host::UserInfo),
    ]
}

fn port() -> impl Strategy<Value = Option<u16>> {
    prop::option::of(prop::sample::select(vec![7456_u16, 5173, 9999, 80, 443]))
}

/// What a request sends as `Origin`.
#[derive(Debug, Clone)]
enum Origin {
    None,
    Empty,
    Null,
    Url {
        scheme: &'static str,
        host: Host,
        port: Option<u16>,
    },
    /// The listed origin, as listed.
    Listed,
    /// An origin with a path, or a space after it: no origin.
    Junk(&'static str),
}

impl Origin {
    fn text(&self) -> Option<String> {
        match self {
            Self::None => None,
            Self::Empty => Some(String::new()),
            Self::Null => Some("null".to_owned()),
            Self::Url { scheme, host, port } => Some(match port {
                Some(p) => format!("{scheme}://{}:{p}", host.text()),
                None => format!("{scheme}://{}", host.text()),
            }),
            Self::Listed => Some(LISTED.to_owned()),
            Self::Junk(s) => Some((*s).to_owned()),
        }
    }
}

fn origin() -> impl Strategy<Value = Origin> {
    prop_oneof![
        2 => Just(Origin::None),
        1 => Just(Origin::Empty),
        1 => Just(Origin::Null),
        8 => (
            prop::sample::select(vec!["http", "https", "http", "file", "ws"]),
            host(),
            port(),
        )
            .prop_map(|(scheme, host, port)| Origin::Url { scheme, host, port }),
        1 => Just(Origin::Listed),
        1 => prop::sample::select(vec![
            "http://127.0.0.1:7456/",
            "http://127.0.0.1:7456/api",
            "http://localhost:7456?x",
        ])
        .prop_map(Origin::Junk),
    ]
}

/// A request: method and path, `Origin`, `Host` (none, or a host and port).
#[derive(Debug, Clone)]
struct Case {
    post: bool,
    raw: bool,
    origin: Origin,
    host: Option<(Host, Option<u16>)>,
}

fn case() -> impl Strategy<Value = Case> {
    (
        any::<bool>(),
        any::<bool>(),
        origin(),
        prop::option::weighted(0.9, (host(), port())),
    )
        .prop_map(|(post, raw, origin, host)| Case {
            post,
            raw,
            origin,
            host,
        })
}

/// The rule, from the parts of the request.
fn let_in(c: &Case) -> bool {
    let host_ok = |f: &dyn Fn(&Host, u16) -> bool| {
        c.host
            .as_ref()
            .is_some_and(|(h, p)| h.parses() && f(h, p.unwrap_or(80)))
    };
    match &c.origin {
        Origin::None | Origin::Empty => {
            c.host.is_none()
                || host_ok(&|h, _| h.local() || h.name() == "127.0.0.1" || *h == Host::Listed)
        }
        Origin::Null => !c.post && c.raw,
        Origin::Listed => true,
        Origin::Junk(_) => false,
        Origin::Url { scheme, host, port } => {
            if c.origin.text().as_deref() == Some(LISTED) {
                return true;
            }
            if !matches!(*scheme, "http" | "https") {
                return false;
            }
            let portless_get = !c.post && port.is_none() && host.exact_loopback();
            let explicit = host.exact_loopback() && port.is_some_and(|p| PORTS.contains(&p));
            let at = port.unwrap_or(if *scheme == "http" { 80 } else { 443 });
            let same = host.parses()
                && host.local()
                && PORTS.contains(&at)
                && host_ok(&|h, _| h.name() == host.name());
            portless_get || (host_ok(&|_, _| true) && explicit) || same
        }
    }
}

fn request(c: &Case) -> Request<Body> {
    let (method, uri) = match (c.post, c.raw) {
        (false, true) => ("GET", "/api/projects/p1/raw/index.html"),
        (false, false) => ("GET", "/api/version"),
        (true, true) => ("POST", "/api/projects/p1/raw/index.html"),
        (true, false) => ("POST", "/api/projects"),
    };
    let mut r = Request::builder().method(method).uri(uri);
    if let Some(o) = c.origin.text() {
        r = r.header(header::ORIGIN, o);
    }
    if let Some((h, p)) = &c.host {
        let text = match p {
            Some(p) => format!("{}:{p}", h.text()),
            None => h.text(),
        };
        r = r.header(header::HOST, text);
    }
    r.header(header::CONTENT_TYPE, "application/json")
        .body(Body::from("not json"))
        .unwrap()
}

#[test]
fn a_request_is_let_in_exactly_by_its_origin_and_host() {
    let tmp = tempfile::tempdir().unwrap();
    let mut state = common::state_in(tmp.path());
    state.config = Arc::new(od_server::ServerConfig {
        ports: PORTS.to_vec(),
        allowed_origins: vec![LISTED.to_owned()],
        ..(*state.config).clone()
    });
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let app = router(state);
    let mut runner = proptest::test_runner::TestRunner::new(od_testkit::config_cases(512));
    let result = runner.run(&case(), |c| {
        let res = rt.block_on(app.clone().oneshot(request(&c))).unwrap();
        let refused = res.status() == StatusCode::FORBIDDEN;
        prop_assert_eq!(
            !refused,
            let_in(&c),
            "{:?} {:?}: {}",
            c.origin.text(),
            c.host,
            res.status()
        );
        // An origin out of this machine and its LAN, not listed: never in.
        if let Origin::Url { host, .. } = &c.origin
            && !host.local()
            && *host != Host::Listed
        {
            prop_assert!(refused, "{:?} let in", c.origin.text());
        }
        Ok(())
    });
    result.unwrap_or_else(|e| panic!("{e}"));
}
