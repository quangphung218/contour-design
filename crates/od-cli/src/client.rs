//! Blocking HTTP client for the daemon API.

use anyhow::{Context, anyhow};
use od_contracts::ApiErrorResponse;
use reqwest::Url;
use reqwest::blocking::{Client as Http, RequestBuilder, Response};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::time::Duration;

pub struct Client {
    base: Url,
    http: Http,
    /// No total timeout: event streams stay open for the whole run, and a
    /// project ZIP has no limit.
    streaming: Http,
}

/// A refusal the daemon explained: shown as `400 BAD_REQUEST: <message>`;
/// a command whose refusals are meant for the user prints `message` alone.
#[derive(Debug)]
pub struct ApiError {
    pub status: u16,
    /// The wire form (`BAD_REQUEST`).
    pub code: String,
    pub message: String,
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}: {}", self.status, self.code, self.message)
    }
}

impl std::error::Error for ApiError {}

/// One SSE event of a run stream.
#[derive(Debug, Clone, serde::Serialize)]
pub struct StreamEvent {
    pub id: u64,
    pub event: String,
    pub data: serde_json::Value,
}

impl Client {
    pub fn new(base: &str) -> anyhow::Result<Self> {
        Self::with_timeout(base, Duration::from_secs(120))
    }

    /// `timeout`: of a whole request, but a stream or a `GET` download.
    pub(crate) fn with_timeout(base: &str, timeout: Duration) -> anyhow::Result<Self> {
        let base = Url::parse(base).with_context(|| format!("invalid daemon url {base:?}"))?;
        // In an agent's shell: its run's tool token, so what it writes
        // through the daemon is its turn's (#525). The daemon refuses
        // nothing for a token gone; it only takes the write as the app's.
        let mut headers = reqwest::header::HeaderMap::new();
        if let Some(mut token) = std::env::var("OD_TOOL_TOKEN")
            .ok()
            .filter(|t| t.starts_with("odt_"))
            .and_then(|t| reqwest::header::HeaderValue::from_str(&format!("Bearer {t}")).ok())
        {
            token.set_sensitive(true);
            headers.insert(reqwest::header::AUTHORIZATION, token);
        }
        let http = Http::builder()
            .timeout(timeout)
            // Never route loopback calls through a system proxy.
            .no_proxy()
            .default_headers(headers.clone())
            .build()?;
        let streaming = Http::builder()
            .no_proxy()
            .timeout(None)
            .default_headers(headers)
            .build()?;
        Ok(Self {
            base,
            http,
            streaming,
        })
    }

    pub fn base(&self) -> &Url {
        &self.base
    }

    /// Joins percent-encoded path segments onto the base URL.
    fn url(&self, segments: &[&str]) -> anyhow::Result<Url> {
        let mut url = self.base.clone();
        url.path_segments_mut()
            .map_err(|()| anyhow!("daemon url cannot be a base"))?
            .pop_if_empty()
            .extend(segments);
        Ok(url)
    }

    fn send(&self, req: RequestBuilder) -> anyhow::Result<Response> {
        let res = req.send().map_err(|e| {
            if e.is_connect() {
                anyhow!(
                    "cannot reach the daemon at {} (open Contour, or run `od daemon start`)",
                    self.base
                )
            } else {
                anyhow!(e)
            }
        })?;
        if res.status().is_success() {
            return Ok(res);
        }
        let status = res.status();
        let text = res.text().unwrap_or_default();
        match serde_json::from_str::<ApiErrorResponse>(&text) {
            Ok(body) => {
                // Print the wire form (`PROJECT_NOT_FOUND`), not the Rust name.
                let code = serde_json::to_value(body.error.code)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .unwrap_or_default();
                Err(ApiError {
                    status: status.as_u16(),
                    code,
                    message: body.error.message,
                }
                .into())
            }
            Err(_) => Err(anyhow!("{}: {}", status, text.trim())),
        }
    }

    pub fn get_json<T: DeserializeOwned>(&self, segments: &[&str]) -> anyhow::Result<T> {
        Ok(self.send(self.http.get(self.url(segments)?))?.json()?)
    }

    pub fn get_json_query<T: DeserializeOwned>(
        &self,
        segments: &[&str],
        query: &[(&str, &str)],
    ) -> anyhow::Result<T> {
        Ok(self
            .send(self.http.get(self.url(segments)?).query(query))?
            .json()?)
    }

    /// Reads `GET /api/runs/:id/events` until the server closes it, calling
    /// `on_event` for each event (keepalive comments skipped).
    pub fn stream_events(
        &self,
        run_id: &str,
        after: Option<u64>,
        mut on_event: impl FnMut(StreamEvent) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        use std::io::BufRead;
        let mut req = self
            .streaming
            .get(self.url(&["api", "runs", run_id, "events"])?);
        if let Some(after) = after {
            req = req.header("Last-Event-ID", after.to_string());
        }
        let res = self.send(req)?;
        let reader = std::io::BufReader::new(res);
        let mut ev = StreamEvent {
            id: 0,
            event: String::new(),
            data: serde_json::Value::Null,
        };
        let mut data = String::new();
        for line in reader.lines() {
            let line = line?;
            if line.is_empty() {
                if !data.is_empty() {
                    ev.data = serde_json::from_str(&data)?;
                    on_event(std::mem::replace(
                        &mut ev,
                        StreamEvent {
                            id: 0,
                            event: String::new(),
                            data: serde_json::Value::Null,
                        },
                    ))?;
                    data.clear();
                }
                continue;
            }
            if let Some(v) = line.strip_prefix("id:") {
                ev.id = v.trim().parse().unwrap_or(0);
            } else if let Some(v) = line.strip_prefix("event:") {
                v.trim().clone_into(&mut ev.event);
            } else if let Some(v) = line.strip_prefix("data:") {
                data.push_str(v.strip_prefix(' ').unwrap_or(v));
            }
        }
        Ok(())
    }

    pub fn get_bytes(&self, segments: &[&str]) -> anyhow::Result<Vec<u8>> {
        Ok(self
            .send(self.http.get(self.url(segments)?))?
            .bytes()?
            .to_vec())
    }

    pub fn send_json<B: Serialize, T: DeserializeOwned>(
        &self,
        method: &str,
        segments: &[&str],
        body: &B,
    ) -> anyhow::Result<T> {
        let method = reqwest::Method::from_bytes(method.as_bytes())?;
        let req = self.http.request(method, self.url(segments)?).json(body);
        Ok(self.send(req)?.json()?)
    }

    /// [`Self::send_json`] that may take up to `timeout` (a download).
    pub fn send_json_for<B: Serialize, T: DeserializeOwned>(
        &self,
        method: &str,
        segments: &[&str],
        body: &B,
        timeout: Duration,
    ) -> anyhow::Result<T> {
        let method = reqwest::Method::from_bytes(method.as_bytes())?;
        let req = self
            .http
            .request(method, self.url(segments)?)
            .timeout(timeout)
            .json(body);
        Ok(self.send(req)?.json()?)
    }

    pub fn send_empty<T: DeserializeOwned>(
        &self,
        method: &str,
        segments: &[&str],
    ) -> anyhow::Result<T> {
        let method = reqwest::Method::from_bytes(method.as_bytes())?;
        Ok(self
            .send(self.http.request(method, self.url(segments)?))?
            .json()?)
    }

    /// `GET` a download ([`Download`]), however long it takes: a ZIP of a
    /// project of many gigabytes.
    pub fn get_download(
        &self,
        segments: &[&str],
        query: &[(&str, &str)],
    ) -> anyhow::Result<Download> {
        let mut url = self.url(segments)?;
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        Ok(download(self.send(self.streaming.get(url))?))
    }

    /// `POST` JSON, expecting a download back.
    pub fn post_download<B: Serialize>(
        &self,
        segments: &[&str],
        body: &B,
    ) -> anyhow::Result<Download> {
        // Browser exports can take minutes on long decks.
        let req = self
            .http
            .post(self.url(segments)?)
            .timeout(Duration::from_secs(600))
            .json(body);
        Ok(download(self.send(req)?))
    }
}

/// An export on its way: its headers are here, its body is read by
/// [`Self::copy_to`], never held whole (a ZIP can be larger than the memory).
pub struct Download {
    body: Response,
    /// The `Content-Disposition` file name.
    pub name: Option<String>,
    pub mime: String,
    /// `x-od-audio-tracks` of an MP4 export: how many tracks it mixes.
    pub audio_tracks: Option<u32>,
    /// `x-od-page-fit` of a page image or page-sliced PDF: scaled or cut.
    pub page_fit: Option<od_contracts::page_fit::PageFit>,
    /// `x-od-late-content` of a still export: some content may be missing.
    pub late_content: bool,
    /// `x-od-missing-files` of an HTML export: what the page uses
    /// and the file does not hold.
    pub missing_files: Option<od_contracts::missing_files::MissingFiles>,
    /// `x-od-absent-files` of an export of a page: what the page uses and
    /// the project does not have.
    pub absent_files: Option<od_contracts::missing_files::MissingFiles>,
    /// `x-od-left-out` of a ZIP: folders and links it does not hold.
    pub left_out: Option<od_contracts::left_out::LeftOut>,
}

impl Download {
    /// Writes the body to `out` as it comes; how many bytes.
    ///
    /// # Errors
    /// `out`'s, or the daemon stopped before the end: what `out` has then is
    /// not whole.
    pub fn copy_to(&mut self, out: &mut impl std::io::Write) -> std::io::Result<u64> {
        let bytes = std::io::copy(&mut self.body, out)?;
        out.flush()?;
        Ok(bytes)
    }
}

fn download(res: Response) -> Download {
    let header = |name| {
        res.headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    };
    let name = header(reqwest::header::CONTENT_DISPOSITION).and_then(|d| attachment_name(&d));
    let mime = header(reqwest::header::CONTENT_TYPE).unwrap_or_default();
    let audio_tracks = header(reqwest::header::HeaderName::from_static(
        "x-od-audio-tracks",
    ))
    .and_then(|n| n.trim().parse().ok());
    let page_fit = header(reqwest::header::HeaderName::from_static(
        od_contracts::page_fit::HEADER,
    ))
    .and_then(|v| od_contracts::page_fit::PageFit::parse(&v));
    let late_content = header(reqwest::header::HeaderName::from_static(
        od_contracts::late_content::HEADER,
    ));
    let late_content = od_contracts::late_content::is_late(late_content.as_deref());
    let files = |name| {
        header(reqwest::header::HeaderName::from_static(name))
            .and_then(|v| od_contracts::missing_files::MissingFiles::parse(&v))
    };
    let missing_files = files(od_contracts::missing_files::HEADER);
    let absent_files = files(od_contracts::missing_files::ABSENT_HEADER);
    let left_out = header(reqwest::header::HeaderName::from_static(
        od_contracts::left_out::HEADER,
    ))
    .and_then(|v| od_contracts::left_out::LeftOut::parse(&v));
    Download {
        body: res,
        name,
        mime,
        audio_tracks,
        page_fit,
        late_content,
        missing_files,
        absent_files,
        left_out,
    }
}

/// The file name of a `Content-Disposition` header (`filename*` preferred),
/// reduced to a bare name so a server cannot pick the directory.
pub fn attachment_name(disposition: &str) -> Option<String> {
    let mut plain = None;
    for part in disposition.split(';').map(str::trim) {
        if let Some(v) = part.strip_prefix("filename*=") {
            let encoded = v.strip_prefix("UTF-8''").unwrap_or(v);
            let mut bytes = Vec::new();
            let raw = encoded.as_bytes();
            let mut i = 0;
            while i < raw.len() {
                let hex = |b: u8| char::from(b).to_digit(16);
                match (
                    raw[i],
                    raw.get(i + 1).copied().and_then(hex),
                    raw.get(i + 2).copied().and_then(hex),
                ) {
                    (b'%', Some(h), Some(l)) => {
                        bytes.push(u8::try_from(h * 16 + l).unwrap_or(b'_'));
                        i += 3;
                    }
                    (b, _, _) => {
                        bytes.push(b);
                        i += 1;
                    }
                }
            }
            plain = String::from_utf8(bytes).ok().or(plain);
            break;
        }
        if let Some(v) = part.strip_prefix("filename=") {
            plain = Some(v.trim_matches('"').to_owned());
        }
    }
    plain
        .map(|n| n.rsplit(['/', '\\']).next().unwrap_or("").to_owned())
        .filter(|n| !n.is_empty() && n != "." && n != "..")
}
