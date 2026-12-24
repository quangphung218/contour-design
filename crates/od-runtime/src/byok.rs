//! Bring-your-own-key runtime (spec 1.5): no CLI, the daemon streams the
//! provider API itself with the user's key, the Anthropic Messages API,
//! any OpenAI-compatible `chat/completions` endpoint, or Azure OpenAI (the
//! same JSON at a per-deployment URL with `api-version`).
//!
//! The profile has no tools, so the model is told to answer with one
//! `<artifact>` block; the engine turns it into a project file like any
//! plain-text runtime. The key lives in `<data>/app-config.json` under
//! `byok` (written `0600` by the daemon) and is only ever sent to the
//! configured endpoint.

use crate::byok_probe::error_detail;
use od_contracts::{
    AgentEvent, EMPTY_REPLY_CODE, FailureCategory, OUTPUT_LIMIT_CODE, PROVIDER_DENIED_CODE,
    PROVIDER_DOWN_CODE, PROVIDER_KEY_CODE, PROVIDER_LIMIT_CODE, PROVIDER_LOST_CODE,
    PROVIDER_NO_ADDRESS_CODE, PROVIDER_REQUEST_CODE, PROVIDER_UNREACHABLE_CODE, REPLY_CUT_CODE,
    REPLY_REFUSED_CODE, artifact, next_step,
};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::sync::mpsc;

/// `app-config.json` key holding [`ByokConfig`].
pub const APP_CONFIG_KEY: &str = "byok";

pub const ANTHROPIC_BASE_URL: &str = "https://api.anthropic.com";
pub const OPENAI_BASE_URL: &str = "https://api.openai.com/v1";
pub const ANTHROPIC_DEFAULT_MODEL: &str = "claude-opus-5-5";
pub const OPENAI_DEFAULT_MODEL: &str = "gpt-5";
pub const ANTHROPIC_VERSION: &str = "2026-10-21";
/// Azure OpenAI `api-version` when the config names none (the original's).
pub const AZURE_API_VERSION: &str = "2024-10-21";
const DEFAULT_MAX_TOKENS: u64 = 64_000;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

/// Prepended as the system prompt: one self-contained `<artifact>`.
pub const SYSTEM_PROMPT: &str = "You are running inside Contour without tools: you cannot \
read or write files or run commands. Answer with exactly one \
<artifact identifier=\"index\" type=\"text/html\" title=\"...\"> ... </artifact> block that \
contains a complete, self-contained HTML document (all CSS and JavaScript inline, no external \
dependencies). When the message shows a current file and you change it, use the identifier and \
type given with that file instead, one block for each file you change. One or two plain sentences before the block are fine. Do not \
wrap the artifact in Markdown code fences. Files the user attached, images included, reach you \
as names only, unless the message shows their text: you cannot see what they hold, so never \
describe or copy it; say so when the request depends on it.";

/// [`SYSTEM_PROMPT`] of a turn that writes no file (Ask, Plan).
pub const READ_ONLY_SYSTEM_PROMPT: &str = "You are running inside Contour without tools: you \
cannot read or write files or run commands, and this turn saves no file. Answer in Markdown \
prose. Files the user attached, images included, reach you as names only, unless the message \
shows their text: you cannot see what they hold, so never describe or copy it; say so when the \
request depends on it.";

/// What the user reads when an answer stops at the model's output limit.
const OUTPUT_LIMIT: &str = "The answer was cut at the model's output limit, so no file was \
written. Ask for a shorter page, or choose a model with a higher limit.";

/// What the user reads when the provider ends an answer early.
const REPLY_CUT: &str = "The provider ended the answer before it was complete, so no file was \
written.";

/// What the user reads when an answer holds nothing.
const EMPTY_REPLY: &str = "The model sent an empty answer, so no file was written. Retry, or \
choose another model.";

/// What the user reads when the provider refuses.
const REPLY_REFUSED: &str = "The provider refused the request, so no file was written. Change \
the request, or choose another model.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ByokProtocol {
    Anthropic,
    /// OpenAI or any OpenAI-compatible endpoint.
    OpenAi,
    /// Azure OpenAI: the base URL is the resource endpoint
    /// (`https://<resource>.openai.azure.com`), the model is the
    /// deployment name, the key goes in `api-key`.
    Azure,
}

impl ByokProtocol {
    /// Reads `anthropic`, `openai` (or `openai-compatible`) and `azure`.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "anthropic" => Some(Self::Anthropic),
            "openai" | "openai-compatible" => Some(Self::OpenAi),
            "azure" => Some(Self::Azure),
            _ => None,
        }
    }

    /// The name stored in `app-config.json`.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Anthropic => "anthropic",
            Self::OpenAi => "openai",
            Self::Azure => "azure",
        }
    }

    /// The model when neither the run nor the config names one.
    #[must_use]
    pub fn default_model(self) -> &'static str {
        match self {
            Self::Anthropic => ANTHROPIC_DEFAULT_MODEL,
            Self::OpenAi => OPENAI_DEFAULT_MODEL,
            Self::Azure => AZURE_DEFAULT_DEPLOYMENT,
        }
    }

    /// The provider's own host; Azure has none (every resource has its own).
    #[must_use]
    pub fn default_base_url(self) -> &'static str {
        match self {
            Self::Anthropic => ANTHROPIC_BASE_URL,
            Self::OpenAi => OPENAI_BASE_URL,
            Self::Azure => "",
        }
    }
}

/// Azure has no shared host: without the resource endpoint nothing can be
/// called, and retrying will not help.
pub const AZURE_NEEDS_BASE: &str =
    "Azure OpenAI needs the resource endpoint, like https://<resource>.openai.azure.com";

/// Deployment name tried when an Azure config names none.
pub const AZURE_DEFAULT_DEPLOYMENT: &str = "gpt-4o-mini";

/// The `chat/completions` URL of an Azure OpenAI resource (the original's
/// `buildAzureChatCompletionsUrl`): `<base>/openai/deployments/<model>/…`
/// with `api-version`, or, for a base already on the versioned
/// `/openai/v1` path, `<base>/chat/completions` (the model then goes in
/// the body, see [`azure_versioned`]).
#[must_use]
pub fn azure_chat_url(base: &str, model: &str, api_version: Option<&str>) -> String {
    let base = base.trim().trim_end_matches('/');
    let version = api_version.map(str::trim).filter(|v| !v.is_empty());
    if azure_versioned(base) {
        return match version {
            Some(v) => format!("{base}/chat/completions?api-version={}", encode(v)),
            None => format!("{base}/chat/completions"),
        };
    }
    format!(
        "{base}/openai/deployments/{}/chat/completions?api-version={}",
        encode(model),
        encode(version.unwrap_or(AZURE_API_VERSION))
    )
}

/// Whether an Azure base URL is on the versioned `/openai/v<N>` path.
#[must_use]
pub fn azure_versioned(base: &str) -> bool {
    let path = base
        .split_once("://")
        .map_or(base, |(_, rest)| rest)
        .split_once('/')
        .map_or("", |(_, p)| p);
    let mut parts = path.split('/');
    while let Some(part) = parts.next() {
        if part == "openai"
            && parts
                .next()
                .and_then(|v| v.strip_prefix('v'))
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        {
            return true;
        }
    }
    false
}

/// Percent-encodes a path segment or query value (RFC 3986 unreserved kept).
fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The user's provider settings.
#[derive(Clone, PartialEq, Eq)]
pub struct ByokConfig {
    pub protocol: ByokProtocol,
    pub api_key: String,
    pub base_url: Option<String>,
    pub model: Option<String>,
    pub max_tokens: Option<u64>,
    /// Azure OpenAI `api-version`; [`AZURE_API_VERSION`] when unset.
    pub api_version: Option<String>,
}

impl std::fmt::Debug for ByokConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ByokConfig")
            .field("protocol", &self.protocol)
            .field("api_key", &"<redacted>")
            .field("base_url", &self.base_url)
            .field("model", &self.model)
            .field("max_tokens", &self.max_tokens)
            .field("api_version", &self.api_version)
            .finish()
    }
}

fn non_empty(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

impl ByokConfig {
    /// Reads the `byok` object itself.
    #[must_use]
    pub fn from_value(byok: &Value) -> Option<Self> {
        let protocol = ByokProtocol::parse(&non_empty(byok, "protocol")?)?;
        Some(Self {
            protocol,
            api_key: non_empty(byok, "apiKey")?,
            base_url: non_empty(byok, "baseUrl"),
            model: non_empty(byok, "model"),
            max_tokens: byok.get("maxTokens").and_then(Value::as_u64),
            api_version: non_empty(byok, "apiVersion"),
        })
    }

    /// Adds the protocol's auth headers.
    pub fn authed(&self, builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        match self.protocol {
            ByokProtocol::Anthropic => builder
                .header("x-api-key", &self.api_key)
                .header("anthropic-version", ANTHROPIC_VERSION),
            ByokProtocol::OpenAi => builder.bearer_auth(&self.api_key),
            ByokProtocol::Azure => builder.header("api-key", &self.api_key),
        }
    }

    fn url(&self, model: &str) -> String {
        match self.protocol {
            ByokProtocol::Azure => azure_chat_url(
                self.base_url.as_deref().unwrap_or_default(),
                model,
                self.api_version.as_deref(),
            ),
            ByokProtocol::Anthropic => {
                let base = self
                    .base_url
                    .as_deref()
                    .unwrap_or(ANTHROPIC_BASE_URL)
                    .trim_end_matches('/');
                if base.ends_with("/v1") {
                    format!("{base}/messages")
                } else {
                    format!("{base}/v1/messages")
                }
            }
            ByokProtocol::OpenAi => {
                let base = self
                    .base_url
                    .as_deref()
                    .unwrap_or(OPENAI_BASE_URL)
                    .trim_end_matches('/');
                format!("{base}/chat/completions")
            }
        }
    }

    /// Protocol and host for the run's `start.bin`: the rest of the address
    /// may hold the key.
    #[must_use]
    pub fn label(&self) -> String {
        let host = origin_of(&self.url("")).unwrap_or_default();
        format!("byok:{} {host}", self.protocol.name())
    }
}

/// One BYOK call.
#[derive(Debug, Clone)]
pub struct ByokRequest {
    pub config: ByokConfig,
    /// The run's model; falls back to the configured one, then the default.
    pub model: Option<String>,
    pub prompt: String,
    /// The turn writes no file: the model is not asked for one.
    pub read_only: bool,
}

/// Why a call failed, classified for the retry policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ByokFailure {
    pub category: FailureCategory,
    pub message: String,
    /// `error.code`, for a cause the UI words itself.
    pub code: Option<&'static str>,
    /// `error.params`: the detail shown after those words.
    pub params: Vec<String>,
}

impl ByokFailure {
    fn new(category: FailureCategory, message: impl Into<String>) -> Self {
        Self {
            category,
            message: message.into(),
            code: None,
            params: Vec::new(),
        }
    }

    /// A failure the UI words itself, with `detail` after its words.
    fn coded(
        category: FailureCategory,
        code: &'static str,
        detail: Option<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            code: Some(code),
            params: detail.into_iter().collect(),
            ..Self::new(category, message)
        }
    }

    /// As it is stored and shown: with no `key` in it, as a provider may
    /// repeat the key in its error, and not too long.
    fn told(self, key: &str) -> Self {
        Self {
            message: brief(&self.message, key),
            params: self.params.iter().map(|p| brief(p, key)).collect(),
            ..self
        }
    }

    /// The answer stopped at the model's output limit: the same request
    /// would stop there again, so it is not retried on its own.
    fn output_limit() -> Self {
        Self {
            code: Some(OUTPUT_LIMIT_CODE),
            ..Self::new(FailureCategory::AgentError, OUTPUT_LIMIT)
        }
    }

    /// The provider ended the answer before it was complete.
    pub(crate) fn reply_cut() -> Self {
        Self {
            code: Some(REPLY_CUT_CODE),
            ..Self::new(FailureCategory::Transient, REPLY_CUT)
        }
    }

    /// The answer ended well and holds nothing. Not asked again on its own:
    /// the same request tends to get the same answer, and thinking is paid.
    fn empty_reply() -> Self {
        Self {
            code: Some(EMPTY_REPLY_CODE),
            ..Self::new(FailureCategory::AgentError, EMPTY_REPLY)
        }
    }

    /// The provider's content filter, or the model, refused.
    fn refused() -> Self {
        Self {
            code: Some(REPLY_REFUSED_CODE),
            ..Self::new(FailureCategory::AgentError, REPLY_REFUSED)
        }
    }
}

/// Whether a provider's `error` object says that it refused the content.
/// Azure answers a filtered prompt with HTTP 400 and a `code`. OpenRouter
/// has the HTTP status there (403, as for a key without permission) and the
/// cause in `metadata.error_type`. Moonshot answers HTTP 400 with only a
/// `type`.
fn is_refusal_error(error: &Value) -> bool {
    [
        error.get("code"),
        error.get("type"),
        error.pointer("/metadata/error_type"),
    ]
    .into_iter()
    .flatten()
    .filter_map(Value::as_str)
    .any(|cause| {
        matches!(
            cause,
            "content_filter" | "content_policy_violation" | "refusal"
        )
    })
}

/// Checks the text of an answer that the provider says is whole. A
/// `read_only` turn (Ask, Plan) saves no block.
///
/// # Errors
/// It stops inside a page (#660); it holds nothing to read, or a block with
/// nothing in it, which would blank the user's page (#689).
pub(crate) fn check_answer(text: &str, read_only: bool) -> Result<(), ByokFailure> {
    let blocks = artifact::blocks(text);
    if blocks.open.is_some_and(|open| open.content.is_some()) {
        return Err(ByokFailure::reply_cut());
    }
    let blank = blocks
        .whole
        .iter()
        .filter(|b| text[b.content.clone()].trim().is_empty())
        .count();
    let blanks_a_page = blank > 0 && !read_only;
    let says_nothing = blank == blocks.whole.len() && is_blank_prose(&artifact::strip(text));
    if blanks_a_page || says_nothing {
        return Err(ByokFailure::empty_reply());
    }
    Ok(())
}

/// Whether `prose` is only blanks, next-step markers, and the thinking that
/// some compatible servers (Ollama, LM Studio) send as `<think>` text; some
/// leave out the opening tag, as the model's chat template holds it.
fn is_blank_prose(prose: &str) -> bool {
    let prose = next_step::strip(prose);
    let mut rest = prose.trim();
    while let Some(thinking) = rest.strip_prefix("<think>") {
        rest = thinking
            .split_once("</think>")
            .map_or("", |(_, after)| after.trim_start());
    }
    rest.is_empty() || (rest.ends_with("</think>") && !rest.contains("<think>"))
}

/// The shortest key taken out of a text: a local server takes any word as
/// its key (`none`, `ollama`), which is no secret and may be in any text.
const SECRET_CHARS: usize = 8;

/// The longest detail shown.
const DETAIL_CHARS: usize = 300;

/// `text` with the API key taken out, as it is and percent-encoded.
fn cut_key(text: &str, key: &str) -> String {
    if key.chars().count() < SECRET_CHARS {
        return text.to_owned();
    }
    text.replace(key, "***").replace(&encode(key), "***")
}

/// The code that says what an HTTP status means for the user.
fn code_of_status(status: u16) -> &'static str {
    match status {
        401 => PROVIDER_KEY_CODE,
        403 => PROVIDER_DENIED_CODE,
        402 | 429 => PROVIDER_LIMIT_CODE,
        500..=599 => PROVIDER_DOWN_CODE,
        _ => PROVIDER_REQUEST_CODE,
    }
}

/// The code of an `error` object inside a stream that began well. It names
/// its cause by a word (Anthropic's `type`, OpenAI's `code` or `type`) or by
/// the HTTP status (OpenRouter). One not known here is the provider's own.
fn code_of_error(error: &Value) -> &'static str {
    let causes = [error.get("code"), error.get("type")];
    for cause in causes.into_iter().flatten() {
        if let Some(status) = cause.as_u64().and_then(|n| u16::try_from(n).ok()) {
            return code_of_status(status);
        }
        let code = match cause.as_str().unwrap_or_default() {
            "authentication_error" | "invalid_api_key" => PROVIDER_KEY_CODE,
            "permission_error" => PROVIDER_DENIED_CODE,
            "rate_limit_error" | "rate_limit_exceeded" | "insufficient_quota" | "billing_error" => {
                PROVIDER_LIMIT_CODE
            }
            "invalid_request_error"
            | "not_found_error"
            | "model_not_found"
            | "context_length_exceeded"
            | "request_too_large" => PROVIDER_REQUEST_CODE,
            _ => continue,
        };
        return code;
    }
    PROVIDER_DOWN_CODE
}

/// A provider's text as one line, not too long. `key` goes before the text
/// is cut: a part of it is no less secret.
pub(crate) fn brief(text: &str, key: &str) -> String {
    let text = cut_key(text, key);
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    line.chars().take(DETAIL_CHARS).collect()
}

fn http_failure(status: u16, body: &str) -> ByokFailure {
    if serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v.get("error").map(is_refusal_error))
        == Some(true)
    {
        return ByokFailure::refused();
    }
    let said = error_detail(body);
    let category = match status {
        429 => FailureCategory::RateLimit,
        500..=599 => FailureCategory::Transient,
        _ => FailureCategory::AgentError,
    };
    let what = match status {
        401 | 403 => "the provider rejected the API key",
        _ => "the provider returned an error",
    };
    let detail = if said.is_empty() {
        format!("HTTP {status}")
    } else {
        format!("HTTP {status}: {said}")
    };
    ByokFailure::coded(
        category,
        code_of_status(status),
        Some(detail),
        format!("{what} (HTTP {status}): {said}"),
    )
}

/// Scheme, host and port of an address: the rest may hold a key.
pub(crate) fn origin_of(url: &str) -> Option<String> {
    let url = reqwest::Url::parse(url).ok()?;
    let origin = url.origin();
    origin.is_tuple().then(|| origin.ascii_serialization())
}

impl ByokRequest {
    fn model(&self) -> String {
        self.model
            .clone()
            .filter(|m| !m.is_empty() && m != "default")
            .or_else(|| self.config.model.clone())
            .unwrap_or_else(|| self.config.protocol.default_model().to_owned())
    }

    fn body(&self) -> Value {
        let model = self.model();
        let system = if self.read_only {
            READ_ONLY_SYSTEM_PROMPT
        } else {
            SYSTEM_PROMPT
        };
        match self.config.protocol {
            ByokProtocol::Anthropic => json!({
                "model": model,
                "max_tokens": self.config.max_tokens.unwrap_or(DEFAULT_MAX_TOKENS),
                "stream": true,
                "system": system,
                "messages": [{"role": "user", "content": self.prompt}],
            }),
            ByokProtocol::OpenAi | ByokProtocol::Azure => {
                let mut body = json!({
                    "model": model,
                    "stream": true,
                    "stream_options": {"include_usage": true},
                    "messages": [
                        {"role": "system", "content": system},
                        {"role": "user", "content": self.prompt},
                    ],
                });
                if let Some(n) = self.config.max_tokens {
                    body["max_tokens"] = json!(n);
                }
                // A deployment URL names the model already.
                if self.config.protocol == ByokProtocol::Azure
                    && !azure_versioned(self.config.base_url.as_deref().unwrap_or_default())
                    && let Some(b) = body.as_object_mut()
                {
                    b.remove("model");
                }
                body
            }
        }
    }
}

/// Streams one call, sending normalized events to `tx` and a final
/// `usage`. Dropping the future aborts the request.
///
/// # Errors
/// HTTP, transport or in-stream provider errors, classified; an answer that
/// stopped at the output limit or before its end (#660), or that the
/// provider refused (#689), after its `usage`.
pub async fn stream(req: ByokRequest, tx: mpsc::Sender<AgentEvent>) -> Result<(), ByokFailure> {
    let key = req.config.api_key.clone();
    stream_answer(req, tx)
        .await
        .map_err(|failure| failure.told(&key))
}

async fn stream_answer(req: ByokRequest, tx: mpsc::Sender<AgentEvent>) -> Result<(), ByokFailure> {
    if req.config.protocol == ByokProtocol::Azure
        && req
            .config
            .base_url
            .as_deref()
            .is_none_or(|b| b.trim().is_empty())
    {
        return Err(ByokFailure::coded(
            FailureCategory::AgentError,
            PROVIDER_NO_ADDRESS_CODE,
            None,
            AZURE_NEEDS_BASE,
        ));
    }
    // No redirects: reqwest keeps custom headers (`x-api-key`) when one
    // points at another host, and a provider API never needs one.
    let client = reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| ByokFailure::new(FailureCategory::SpawnFailed, e.to_string()))?;
    let url = req.config.url(&req.model());
    let builder = client
        .post(&url)
        .header("content-type", "application/json")
        .header("accept", "text/event-stream");
    let mut res = req
        .config
        .authed(builder)
        .json(&req.body())
        .send()
        .await
        .map_err(|e| {
            // Its text without the address, whose path or query may hold a key.
            let e = e.without_url();
            let origin = origin_of(&url);
            let at = origin.as_deref().unwrap_or("its address");
            let message = format!("could not reach the provider at {at}: {e}");
            ByokFailure::coded(
                FailureCategory::Transient,
                PROVIDER_UNREACHABLE_CODE,
                origin,
                message,
            )
        })?;
    let status = res.status();
    if !status.is_success() {
        let body = res.text().await.unwrap_or_default();
        return Err(http_failure(status.as_u16(), &body));
    }
    let mut decoder = SseDecoder::new(req.config.protocol);
    let mut buf: Vec<u8> = Vec::new();
    loop {
        let chunk = res.chunk().await.map_err(|e| {
            ByokFailure::coded(
                FailureCategory::Transient,
                PROVIDER_LOST_CODE,
                None,
                format!("stream interrupted: {}", e.without_url()),
            )
        })?;
        let Some(chunk) = chunk else { break };
        buf.extend_from_slice(&chunk);
        while let Some(block) = take_block(&mut buf) {
            let mut events = Vec::new();
            decoder.block(&block, &mut events)?;
            for ev in events {
                if tx.send(ev).await.is_err() {
                    return Ok(());
                }
            }
            if decoder.finished {
                break;
            }
        }
        if decoder.finished {
            buf.clear();
            break;
        }
    }
    if !buf.is_empty() {
        let block = String::from_utf8_lossy(&std::mem::take(&mut buf)).into_owned();
        let mut events = Vec::new();
        decoder.block(&block, &mut events)?;
        for ev in events {
            let _ = tx.send(ev).await;
        }
    }
    let _ = tx.send(decoder.usage_event()).await;
    decoder.verdict()
}

/// Cuts one SSE event (up to a blank line) off the front of `buf`.
fn take_block(buf: &mut Vec<u8>) -> Option<String> {
    let (end, sep) = buf
        .windows(2)
        .position(|w| w == b"\n\n")
        .map(|i| (i, 2))
        .or_else(|| {
            buf.windows(4)
                .position(|w| w == b"\r\n\r\n")
                .map(|i| (i, 4))
        })?;
    let block = String::from_utf8_lossy(&buf[..end]).into_owned();
    buf.drain(..end + sep);
    Some(block)
}

/// Sends `text` on as words of the answer, when it is some. Returns whether.
fn push_text(text: Option<&Value>, out: &mut Vec<AgentEvent>) -> bool {
    let Some(t) = text.and_then(Value::as_str).filter(|t| !t.is_empty()) else {
        return false;
    };
    out.push(AgentEvent::TextDelta {
        delta: t.to_owned(),
    });
    true
}

/// Turns SSE event blocks into normalized events.
#[derive(Debug)]
pub struct SseDecoder {
    protocol: ByokProtocol,
    thinking_started: bool,
    usage: serde_json::Map<String, Value>,
    stop_reason: Option<String>,
    /// The model answered in `delta.refusal` (OpenAI), whatever it says of
    /// the stop.
    refused: bool,
    finished: bool,
}

impl SseDecoder {
    #[must_use]
    pub fn new(protocol: ByokProtocol) -> Self {
        Self {
            protocol,
            thinking_started: false,
            usage: serde_json::Map::new(),
            stop_reason: None,
            refused: false,
            finished: false,
        }
    }

    fn thinking(&mut self, delta: &str, out: &mut Vec<AgentEvent>) {
        if delta.is_empty() {
            return;
        }
        if !self.thinking_started {
            self.thinking_started = true;
            out.push(AgentEvent::ThinkingStart);
        }
        out.push(AgentEvent::ThinkingDelta {
            delta: delta.to_owned(),
        });
    }

    fn add_usage(&mut self, src: &Value, keys: &[(&str, &str)]) {
        for (from, to) in keys {
            if let Some(n) = src.get(*from).filter(|v| v.is_number()) {
                self.usage.insert((*to).to_owned(), n.clone());
            }
        }
    }

    /// Handles one event block (`event:`/`data:` lines).
    ///
    /// # Errors
    /// An in-stream `error` event.
    pub fn block(&mut self, block: &str, out: &mut Vec<AgentEvent>) -> Result<(), ByokFailure> {
        let data: String = block
            .lines()
            .filter_map(|l| l.strip_prefix("data:"))
            .map(|d| d.strip_prefix(' ').unwrap_or(d))
            .collect::<Vec<_>>()
            .join("\n");
        if data.is_empty() {
            return Ok(());
        }
        if data.trim() == "[DONE]" {
            self.finished = true;
            return Ok(());
        }
        let Ok(v) = serde_json::from_str::<Value>(&data) else {
            return Ok(());
        };
        match self.protocol {
            ByokProtocol::Anthropic => self.anthropic(&v, out),
            ByokProtocol::OpenAi | ByokProtocol::Azure => self.openai(&v, out),
        }
    }

    fn anthropic(&mut self, v: &Value, out: &mut Vec<AgentEvent>) -> Result<(), ByokFailure> {
        match v.get("type").and_then(Value::as_str).unwrap_or_default() {
            "message_start" => {
                if let Some(u) = v.pointer("/message/usage") {
                    self.add_usage(
                        u,
                        &[
                            ("input_tokens", "input_tokens"),
                            ("cache_read_input_tokens", "cached_read_tokens"),
                            ("cache_creation_input_tokens", "cached_write_tokens"),
                        ],
                    );
                }
            }
            "content_block_delta" => {
                let delta = v.get("delta").unwrap_or(&Value::Null);
                match delta.get("type").and_then(Value::as_str) {
                    Some("text_delta") => {
                        if let Some(t) = delta.get("text").and_then(Value::as_str)
                            && !t.is_empty()
                        {
                            out.push(AgentEvent::TextDelta {
                                delta: t.to_owned(),
                            });
                        }
                    }
                    Some("thinking_delta") => {
                        let t = delta.get("thinking").and_then(Value::as_str).unwrap_or("");
                        self.thinking(t, out);
                    }
                    _ => {}
                }
            }
            "message_delta" => {
                if let Some(u) = v.get("usage") {
                    self.add_usage(u, &[("output_tokens", "output_tokens")]);
                }
                if let Some(r) = v.pointer("/delta/stop_reason").and_then(Value::as_str) {
                    self.stop_reason = Some(r.to_owned());
                }
            }
            "message_stop" => self.finished = true,
            "error" => {
                let error = v.get("error").unwrap_or(&Value::Null);
                if is_refusal_error(error) {
                    return Err(ByokFailure::refused());
                }
                let kind = v
                    .pointer("/error/type")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let message = v
                    .pointer("/error/message")
                    .and_then(Value::as_str)
                    .unwrap_or("provider error");
                let category = match kind {
                    "rate_limit_error" => FailureCategory::RateLimit,
                    "overloaded_error" | "api_error" => FailureCategory::Transient,
                    _ => FailureCategory::AgentError,
                };
                return Err(ByokFailure::coded(
                    category,
                    code_of_error(error),
                    Some(message.to_owned()),
                    format!("{kind}: {message}"),
                ));
            }
            _ => {}
        }
        Ok(())
    }

    fn openai(&mut self, v: &Value, out: &mut Vec<AgentEvent>) -> Result<(), ByokFailure> {
        if let Some(err) = v.get("error").filter(|e| !e.is_null()) {
            if is_refusal_error(err) {
                return Err(ByokFailure::refused());
            }
            let message = err
                .get("message")
                .unwrap_or(err)
                .as_str()
                .map_or_else(|| err.to_string(), str::to_owned);
            return Err(ByokFailure::coded(
                FailureCategory::AgentError,
                code_of_error(err),
                Some(message.clone()),
                message,
            ));
        }
        if let Some(choice) = v.pointer("/choices/0") {
            let delta = choice.get("delta").unwrap_or(&Value::Null);
            if let Some(r) = delta
                .get("reasoning_content")
                .or_else(|| delta.get("reasoning"))
                .and_then(Value::as_str)
            {
                self.thinking(r, out);
            }
            // Mistral sends a list of parts while the model thinks; the last
            // of them holds the first words of the answer too.
            for part in delta
                .get("content")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                for thought in part
                    .get("thinking")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    let t = thought.get("text").and_then(Value::as_str).unwrap_or("");
                    self.thinking(t, out);
                }
                push_text(part.get("text"), out);
            }
            push_text(delta.get("content"), out);
            // The words of a refusal are the answer the user reads.
            self.refused |= push_text(delta.get("refusal"), out);
            if let Some(r) = choice.get("finish_reason").and_then(Value::as_str) {
                self.stop_reason = Some(r.to_owned());
            }
        }
        if let Some(u) = v.get("usage").filter(|u| u.is_object()) {
            self.add_usage(
                u,
                &[
                    ("prompt_tokens", "input_tokens"),
                    ("completion_tokens", "output_tokens"),
                    ("total_tokens", "total_tokens"),
                ],
            );
        }
        Ok(())
    }

    /// Whether the answer came whole, once the body ended: a provider says
    /// why it stopped, or at least that it did (`[DONE]`, `message_stop`).
    /// A reason not known here is no failure: `check_answer` then goes by
    /// the text that came.
    ///
    /// # Errors
    /// A refusal; the output limit; a stop the provider says is its own
    /// failure; a body that ended with neither.
    pub fn verdict(&self) -> Result<(), ByokFailure> {
        if self.refused {
            return Err(ByokFailure::refused());
        }
        let Some(reason) = &self.stop_reason else {
            return if self.finished {
                Ok(())
            } else {
                Err(ByokFailure::reply_cut())
            };
        };
        // Gemini's own names are upper case, and a gateway may add detail
        // (`content_filter: SAFETY`).
        let reason = reason.to_ascii_lowercase();
        match reason.split(':').next().unwrap_or_default().trim() {
            // OpenAI and Azure; Anthropic; Mistral; Anthropic and Z.ai.
            "length" | "max_tokens" | "model_length" | "model_context_window_exceeded" => {
                Err(ByokFailure::output_limit())
            }
            // OpenAI, Azure, DeepSeek, OpenRouter; Anthropic; Z.ai; Gemini.
            "content_filter" | "refusal" | "sensitive" | "safety" | "recitation"
            | "prohibited_content" | "blocklist" | "spii" => Err(ByokFailure::refused()),
            // OpenRouter and Mistral; Z.ai; DeepSeek.
            "error" | "network_error" | "insufficient_system_resource" => {
                Err(ByokFailure::reply_cut())
            }
            _ => Ok(()),
        }
    }

    /// The closing `usage` event.
    #[must_use]
    pub fn usage_event(&self) -> AgentEvent {
        AgentEvent::Usage {
            usage: (!self.usage.is_empty()).then(|| Value::Object(self.usage.clone())),
            cost_usd: None,
            duration_ms: None,
            stop_reason: self
                .stop_reason
                .clone()
                .or_else(|| self.finished.then(|| "end_turn".to_owned())),
            is_error: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_from_app_config_and_debug_hides_key() {
        let cfg = ByokConfig::from_value(
            &json!({"protocol": "openai", "apiKey": " sk-secret ", "baseUrl": "http://h/v1/"}),
        )
        .unwrap_or_else(|| panic!("config"));
        assert_eq!(cfg.api_key, "sk-secret");
        assert_eq!(cfg.url("m"), "http://h/v1/chat/completions");
        assert!(!format!("{cfg:?}").contains("sk-secret"));
        assert!(!cfg.label().contains("sk-secret"));
        assert!(ByokConfig::from_value(&json!({"protocol": "anthropic"})).is_none());
        let a = ByokConfig::from_value(&json!({"protocol": "anthropic", "apiKey": "k"}))
            .unwrap_or_else(|| panic!("config"));
        assert_eq!(a.url("m"), "https://api.anthropic.com/v1/messages");
    }

    #[test]
    fn azure_calls_a_deployment_with_its_api_version() {
        let cfg = ByokConfig::from_value(&json!({"protocol": "azure", "apiKey": "k", "baseUrl": "https://res.openai.azure.com/", "model": "my gpt", "apiVersion": "2025-01-01-preview"}))
        .unwrap_or_else(|| panic!("config"));
        assert_eq!(cfg.protocol, ByokProtocol::Azure);
        let req = ByokRequest {
            config: cfg.clone(),
            model: None,
            prompt: "hi".to_owned(),
            read_only: false,
        };
        assert_eq!(
            cfg.url(&req.model()),
            "https://res.openai.azure.com/openai/deployments/my%20gpt/chat/completions?api-version=2025-01-01-preview"
        );
        assert!(
            req.body().get("model").is_none(),
            "the URL names the deployment"
        );
        assert_eq!(req.body()["stream"], true);
        // No version given: the default one. A versioned base keeps its path
        // and sends the model in the body.
        assert_eq!(
            azure_chat_url("https://r.openai.azure.com", "d", None),
            "https://r.openai.azure.com/openai/deployments/d/chat/completions?api-version=2024-10-21"
        );
        assert_eq!(
            azure_chat_url("https://r.openai.azure.com/openai/v1/", "d", None),
            "https://r.openai.azure.com/openai/v1/chat/completions"
        );
        let v1 = ByokRequest {
            config: ByokConfig {
                base_url: Some("https://r.openai.azure.com/openai/v1".to_owned()),
                ..cfg
            },
            model: Some("gpt-4o".to_owned()),
            prompt: String::new(),
            read_only: false,
        };
        assert_eq!(v1.body()["model"], "gpt-4o");
        assert!(!azure_versioned(
            "https://r.openai.azure.com/openai/deployments"
        ));
        assert_eq!(ByokProtocol::parse(" Azure "), Some(ByokProtocol::Azure));
    }

    #[test]
    fn http_errors_are_classified() {
        assert_eq!(http_failure(429, "").category, FailureCategory::RateLimit);
        assert_eq!(http_failure(503, "").category, FailureCategory::Transient);
        let f = http_failure(401, r#"{"error":{"message":"invalid x-api-key"}}"#);
        assert_eq!(f.category, FailureCategory::AgentError);
        assert!(f.message.contains("invalid x-api-key"));
        for (status, code, body, detail) in [
            (401, "PROVIDER_KEY", "", "HTTP 401"),
            (403, "PROVIDER_DENIED", "", "HTTP 403"),
            (402, "PROVIDER_LIMIT", "", "HTTP 402"),
            // Ollama's error is a text.
            (
                404,
                "PROVIDER_REQUEST",
                r#"{"error":"model 'x' not found"}"#,
                "HTTP 404: model 'x' not found",
            ),
            (302, "PROVIDER_REQUEST", "", "HTTP 302"),
            (
                502,
                "PROVIDER_DOWN",
                "<html>\n bad  gateway</html>",
                "HTTP 502: <html> bad gateway</html>",
            ),
        ] {
            let f = http_failure(status, body).told("");
            assert_eq!((f.code, f.params), (Some(code), vec![detail.to_owned()]));
        }
    }

    #[test]
    fn an_error_in_the_stream_has_the_code_of_its_cause() {
        for (error, code) in [
            (json!({"type": "authentication_error"}), "PROVIDER_KEY"),
            (json!({"type": "permission_error"}), "PROVIDER_DENIED"),
            (json!({"type": "rate_limit_error"}), "PROVIDER_LIMIT"),
            (json!({"type": "overloaded_error"}), "PROVIDER_DOWN"),
            (json!({"code": 429}), "PROVIDER_LIMIT"),
            (json!({"code": 502}), "PROVIDER_DOWN"),
            (
                json!({"code": null, "type": "insufficient_quota"}),
                "PROVIDER_LIMIT",
            ),
            (
                json!({"code": "model_not_found", "type": "x"}),
                "PROVIDER_REQUEST",
            ),
            (json!("boom"), "PROVIDER_DOWN"),
        ] {
            assert_eq!(code_of_error(&error), code, "{error}");
        }
    }

    /// A provider may repeat the key it was sent; the text is cut at 300
    /// characters, which must not leave the first half of a key.
    #[test]
    fn a_failure_never_holds_the_key() {
        let key = "sk-very/secret+key";
        for before in [0, 270, 280] {
            let body = format!("{}{key} is wrong", "x".repeat(before));
            let f = http_failure(401, &body).told(key);
            assert!(!format!("{f:?}").contains("sk-very"), "{before}: {f:?}");
        }
        let f = ByokFailure::coded(
            FailureCategory::AgentError,
            PROVIDER_DOWN_CODE,
            Some(format!("at ?key={}", encode(key))),
            format!("bad key {key}"),
        )
        .told(key);
        assert_eq!(f.message, "bad key ***");
        assert_eq!(f.params, ["at ?key=***"]);
        // Any word is the key of a local server.
        assert_eq!(cut_key("ollama is down", "ollama"), "ollama is down");
        assert_eq!(
            origin_of("https://me:pass@host:8443/v1?key=abc").as_deref(),
            Some("https://host:8443")
        );
        assert_eq!(origin_of("not an address"), None);
    }
}
