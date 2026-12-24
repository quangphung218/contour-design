//! Async HTTP client for the daemon. Every MCP tool is one or a few calls
//! through this.

use reqwest::{Method, StatusCode, Url};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

/// Default daemon URL (spec 2.5: after `--daemon-url` and `OD_DAEMON_URL`).
pub const DEFAULT_DAEMON_URL: &str = "http://127.0.0.1:7456";

#[derive(Debug, thiserror::Error)]
pub enum DaemonError {
    #[error("cannot reach the Contour daemon at {0} (open Contour, or run `od daemon start`)")]
    Unreachable(String),
    #[error("daemon {status} on {path}: {message}")]
    Status {
        status: u16,
        path: String,
        code: Option<String>,
        message: String,
    },
    #[error("daemon request failed: {0}")]
    Other(String),
}

impl DaemonError {
    #[must_use]
    pub fn status(&self) -> Option<u16> {
        match self {
            Self::Status { status, .. } => Some(*status),
            _ => None,
        }
    }
}

pub type DaemonResult<T> = Result<T, DaemonError>;

/// A raw file read: bytes and the response `Content-Type`.
#[derive(Debug, Clone)]
pub struct Raw {
    pub mime: String,
    pub bytes: Vec<u8>,
}

/// Clones share the base URL, so a switch to the app's new port
/// ([`Daemon::following`]) holds for every tool afterwards.
#[derive(Debug, Clone)]
pub struct Daemon {
    base: Arc<RwLock<Url>>,
    /// The data dir's `daemon.lock`, read again when the daemon stops
    /// answering.
    lock: Option<Arc<PathBuf>>,
    http: reqwest::Client,
}

impl Daemon {
    /// # Errors
    /// An unparsable URL.
    pub fn new(base: &str) -> anyhow::Result<Self> {
        Self::with_bearer(base, None)
    }

    /// A client that sends `Authorization: Bearer <token>` on every
    /// request (an agent's `OD_TOOL_TOKEN`).
    ///
    /// # Errors
    /// An unparsable URL or a token that is not a valid header value.
    pub fn with_bearer(base: &str, token: Option<&str>) -> anyhow::Result<Self> {
        let base = Url::parse(base.trim_end_matches('/'))?;
        let mut headers = reqwest::header::HeaderMap::new();
        if let Some(token) = token.map(str::trim).filter(|t| !t.is_empty()) {
            let mut value = reqwest::header::HeaderValue::from_str(&format!("Bearer {token}"))?;
            value.set_sensitive(true);
            headers.insert(reqwest::header::AUTHORIZATION, value);
        }
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            // Loopback only: never route through a system proxy.
            .no_proxy()
            .default_headers(headers)
            .build()?;
        Ok(Self {
            base: Arc::new(RwLock::new(base)),
            lock: None,
            http,
        })
    }

    /// When a request cannot connect (the app quit, or restarted on
    /// another port), reads `lock` (the data dir's `daemon.lock`) and,
    /// when it names another URL, switches to it and sends the request
    /// there once. Only a refused connection switches: the request never
    /// reached the old daemon, so sending it again does nothing twice.
    #[must_use]
    pub fn following(mut self, lock: PathBuf) -> Self {
        self.lock = Some(Arc::new(lock));
        self
    }

    fn base_url(&self) -> Url {
        self.base
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    #[must_use]
    pub fn base(&self) -> String {
        self.base_url().as_str().trim_end_matches('/').to_owned()
    }

    /// `segments` are percent-encoded one by one.
    #[must_use]
    pub fn url(&self, segments: &[&str]) -> Url {
        let mut url = self.base_url();
        if let Ok(mut path) = url.path_segments_mut() {
            path.pop_if_empty().extend(segments);
        }
        url
    }

    /// `api/projects/<id>/raw/<a>/<b>`: browser-openable file URL.
    #[must_use]
    pub fn raw_url(&self, project: &str, path: &str) -> String {
        let mut segs = vec!["api", "projects", project, "raw"];
        segs.extend(path.split('/').filter(|s| !s.is_empty()));
        self.url(&segs).to_string()
    }

    /// `url` moved onto the URL in `daemon.lock`, when that is another
    /// daemon; the base is switched to it for the requests after. The
    /// daemon is found by origin: the lock records the app's
    /// `http://127.0.0.1:<port>`. A request that failed on the old base
    /// after another one switched it is moved too.
    fn follow_lock(&self, url: &Url) -> Option<Url> {
        let text = std::fs::read_to_string(self.lock.as_deref()?).ok()?;
        let new = Url::parse(text.trim().trim_end_matches('/')).ok()?;
        let mut moved = url.clone();
        moved.set_scheme(new.scheme()).ok()?;
        moved.set_host(new.host_str()).ok()?;
        moved.set_port(new.port()).ok()?;
        let mut base = self.base.write().unwrap_or_else(PoisonError::into_inner);
        if base.origin() != new.origin() {
            let (old, now) = (base.as_str(), new.as_str());
            let (old, now) = (old.trim_end_matches('/'), now.trim_end_matches('/'));
            eprintln!("mcp: no daemon at {old}; using the running app's {now} from daemon.lock");
            *base = new;
        }
        Some(moved)
    }

    async fn send(
        &self,
        method: Method,
        url: Url,
        body: Option<&Value>,
    ) -> DaemonResult<reqwest::Response> {
        let path = url.path().to_owned();
        let request = |url: Url| {
            let mut req = self.http.request(method.clone(), url);
            if let Some(body) = body {
                req = req.json(body);
            }
            req.send()
        };
        let mut sent = request(url.clone()).await;
        if let Err(e) = &sent
            && e.is_connect()
            && let Some(moved) = self.follow_lock(&url)
        {
            sent = request(moved).await;
        }
        let res = sent.map_err(|e| {
            if e.is_connect() || e.is_timeout() {
                DaemonError::Unreachable(self.base())
            } else {
                DaemonError::Other(e.to_string())
            }
        })?;
        if res.status().is_success() {
            return Ok(res);
        }
        let status = res.status();
        let text = res.text().await.unwrap_or_default();
        let parsed: Option<Value> = serde_json::from_str(&text).ok();
        let error = parsed.as_ref().and_then(|v| v.get("error"));
        let code = error
            .and_then(|e| e.get("code"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let message = error
            .and_then(|e| e.get("message"))
            .and_then(Value::as_str)
            .map_or_else(
                || {
                    let t = text.trim();
                    if t.is_empty() {
                        status.canonical_reason().unwrap_or("").to_owned()
                    } else {
                        t.chars().take(500).collect()
                    }
                },
                str::to_owned,
            );
        Err(DaemonError::Status {
            status: status.as_u16(),
            path,
            code,
            message,
        })
    }

    async fn json(&self, res: reqwest::Response) -> DaemonResult<Value> {
        let text = res
            .text()
            .await
            .map_err(|e| DaemonError::Other(e.to_string()))?;
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&text)
            .map_err(|e| DaemonError::Other(format!("invalid JSON from daemon: {e}")))
    }

    /// # Errors
    /// Transport or non-2xx responses.
    pub async fn get(&self, segments: &[&str]) -> DaemonResult<Value> {
        let res = self.send(Method::GET, self.url(segments), None).await?;
        self.json(res).await
    }

    /// # Errors
    /// Transport or non-2xx responses.
    pub async fn get_query(
        &self,
        segments: &[&str],
        query: &[(&str, &str)],
    ) -> DaemonResult<Value> {
        let mut url = self.url(segments);
        url.query_pairs_mut().extend_pairs(query);
        let res = self.send(Method::GET, url, None).await?;
        self.json(res).await
    }

    /// # Errors
    /// Transport or non-2xx responses.
    pub async fn post(&self, segments: &[&str], body: &Value) -> DaemonResult<Value> {
        let res = self
            .send(Method::POST, self.url(segments), Some(body))
            .await?;
        self.json(res).await
    }

    /// # Errors
    /// Transport or non-2xx responses.
    pub async fn delete(&self, segments: &[&str]) -> DaemonResult<Value> {
        let res = self.send(Method::DELETE, self.url(segments), None).await?;
        self.json(res).await
    }

    /// Reads `GET api/projects/<id>/raw/<path>`.
    ///
    /// # Errors
    /// Transport or non-2xx responses.
    pub async fn raw(&self, project: &str, path: &str) -> DaemonResult<Raw> {
        let url = Url::parse(&self.raw_url(project, path))
            .map_err(|e| DaemonError::Other(e.to_string()))?;
        let res = self.send(Method::GET, url, None).await?;
        let mime = res
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("application/octet-stream")
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_owned();
        let bytes = res
            .bytes()
            .await
            .map_err(|e| DaemonError::Other(e.to_string()))?;
        Ok(Raw {
            mime,
            bytes: bytes.to_vec(),
        })
    }

    /// Whether `GET api/health` answers 2xx within `within`.
    pub async fn is_up(&self, within: Duration) -> bool {
        self.http
            .get(self.url(&["api", "health"]))
            .timeout(within)
            .send()
            .await
            .is_ok_and(|res| res.status().is_success())
    }

    /// A finished run's whole SSE log. Best effort: `None` on any failure.
    pub async fn run_events(&self, run_id: &str) -> Option<String> {
        let url = self.url(&["api", "runs", run_id, "events"]);
        let res = self
            .http
            .get(url)
            .header("accept", "text/event-stream")
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .ok()?;
        if res.status() != StatusCode::OK {
            return None;
        }
        res.text().await.ok()
    }
}

/// `(event, data)` of each SSE block.
fn sse_blocks(sse: &str) -> impl Iterator<Item = (&str, String)> {
    sse.split("\n\n").map(|block| {
        let mut event = "message";
        let mut data = String::new();
        for line in block.lines() {
            if let Some(v) = line.strip_prefix("event:") {
                event = v.trim();
            } else if let Some(v) = line.strip_prefix("data:") {
                data.push_str(v.strip_prefix(' ').unwrap_or(v));
            }
        }
        (event, data)
    })
}

/// `artifactPaths` of the run's `end` event (absolute paths the agent
/// wrote), empty when absent.
#[must_use]
pub fn end_artifact_paths(sse: &str) -> Vec<String> {
    sse_blocks(sse)
        .filter(|(event, _)| *event == "end")
        .filter_map(|(_, data)| serde_json::from_str::<Value>(&data).ok())
        .flat_map(|v| {
            v.get("artifactPaths")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
        })
        .filter_map(|p| p.as_str().map(str::to_owned))
        .collect()
}

/// The files an API-key model did not get (#690): the `files` (path and
/// reason) and `more` of the run's `files_not_sent` event.
#[must_use]
pub fn files_not_sent(sse: &str) -> Option<Value> {
    let mut agent = sse_blocks(sse)
        .filter(|(event, _)| *event == "agent")
        .filter_map(|(_, data)| serde_json::from_str::<Value>(&data).ok());
    let mut event = agent.find(|v| v["type"] == "files_not_sent")?;
    event.as_object_mut()?.remove("type");
    Some(event)
}

/// Concatenates `text_delta` text from SSE `agent` events, without the
/// turn's `<od-next>` follow-up markers (protocol, not prose).
#[must_use]
pub fn agent_text(sse: &str) -> String {
    let mut out = String::new();
    for (event, data) in sse_blocks(sse) {
        if event != "agent" {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(&data) else {
            continue;
        };
        if v.get("type").and_then(Value::as_str) == Some("text_delta")
            && let Some(t) = v
                .get("delta")
                .or_else(|| v.get("text"))
                .and_then(Value::as_str)
        {
            out.push_str(t);
        }
    }
    od_contracts::next_step::strip(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_text_leaves_out_next_step_markers() {
        let sse = "event: agent\ndata: {\"type\":\"text_delta\",\"delta\":\"Done.\\n<od-next key=\\\"k1234567\\\" value=\\\"Add a page\\\"/>\"}\n\n";
        assert_eq!(agent_text(sse), "Done.");
    }

    #[test]
    fn joins_text_deltas() {
        let sse = "id: 1\nevent: start\ndata: {}\n\nid: 2\nevent: agent\ndata: {\"type\":\"text_delta\",\"delta\":\"Hel\"}\n\nevent: agent\ndata: {\"type\":\"tool_use\"}\n\nevent: agent\ndata: {\"type\":\"text_delta\",\"text\":\"lo\"}\n\n";
        assert_eq!(agent_text(sse), "Hello");
    }

    #[test]
    fn reads_the_files_the_model_did_not_get() {
        let sse = "event: agent\ndata: {\"type\":\"files_not_sent\",\"files\":[{\"path\":\"a.png\",\"reason\":\"not_text\"}]}\n\nevent: agent\ndata: {\"type\":\"text_delta\",\"delta\":\"Hi\"}\n\n";
        let files = serde_json::json!({"files": [{"path": "a.png", "reason": "not_text"}]});
        assert_eq!(files_not_sent(sse), Some(files));
        assert_eq!(files_not_sent("event: agent\ndata: {}\n\n"), None);
        assert_eq!(agent_text(sse), "Hi");
    }

    #[test]
    fn reads_end_artifact_paths() {
        let sse = "event: agent\ndata: {}\n\nid: 9\nevent: end\ndata: {\"status\":\"succeeded\",\"artifactPaths\":[\"/p/index.html\",\"/p/a.css\"]}\n\n";
        assert_eq!(end_artifact_paths(sse), ["/p/index.html", "/p/a.css"]);
        assert!(end_artifact_paths("event: end\ndata: {}\n\n").is_empty());
    }

    /// A loopback server that answers each request with `body`, or, when
    /// `body` is `None`, accepts and closes without answering.
    fn server(body: Option<&'static str>) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for mut conn in listener.incoming().map_while(Result::ok) {
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") && conn.read(&mut byte).is_ok_and(|n| n == 1) {
                    head.push(byte[0]);
                }
                if let Some(body) = body {
                    let _ = write!(
                        conn,
                        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    );
                }
            }
        });
        url
    }

    /// Nothing listens on port 0: every connection is refused.
    const GONE: &str = "http://127.0.0.1:0";

    #[tokio::test]
    async fn a_refused_daemon_gives_way_to_daemon_lock_for_every_clone() {
        let dir = tempfile::tempdir().unwrap();
        let lock = dir.path().join("daemon.lock");
        let b = server(Some(r#"{"at":"b"}"#));
        std::fs::write(&lock, format!("{b}/\n")).unwrap();
        let daemon = Daemon::new(GONE).unwrap().following(lock);
        let other = daemon.clone();
        assert_eq!(daemon.get(&["api", "x"]).await.unwrap()["at"], "b");
        assert_eq!(other.base(), b);
        assert!(other.raw_url("p", "a.html").starts_with(&b));
    }

    /// A request that reached a daemon which then failed may have done its
    /// work: it is not sent again elsewhere.
    #[tokio::test]
    async fn a_daemon_that_drops_the_request_is_not_left() {
        let dir = tempfile::tempdir().unwrap();
        let lock = dir.path().join("daemon.lock");
        let a = server(None);
        std::fs::write(&lock, server(Some(r#"{"at":"b"}"#))).unwrap();
        let daemon = Daemon::new(&a).unwrap().following(lock);
        assert!(daemon.post(&["api", "x"], &Value::Null).await.is_err());
        assert_eq!(daemon.base(), a);
    }

    /// Without `following`, `daemon.lock` is never read.
    #[tokio::test]
    async fn a_daemon_not_following_stays_put() {
        let daemon = Daemon::new(GONE).unwrap();
        let err = daemon.get(&["api", "x"]).await.unwrap_err();
        assert!(matches!(err, DaemonError::Unreachable(_)), "{err}");
        // On a Mac `od` is the system's octal dump; the app is what a
        // desktop user starts (#443).
        let said = err.to_string();
        assert!(said.contains("open Contour"), "{said}");
        assert!(!said.contains("start it with `od`)"), "{said}");
    }

    #[test]
    fn urls_encode_segments() {
        let d = Daemon::new("http://127.0.0.1:1/").unwrap();
        assert_eq!(
            d.raw_url("p 1", "a/b c.html"),
            "http://127.0.0.1:1/api/projects/p%201/raw/a/b%20c.html"
        );
    }
}
