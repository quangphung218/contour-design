//! M6 runtimes through the real engine (spec 5.7 M6): a mock ACP agent
//! over stdio, a plain-text CLI whose `<artifact>` becomes a file, and BYOK
//! against fake SSE servers on loopback. No real agent, no network beyond
//! 127.0.0.1.

#![allow(clippy::unwrap_used)] // tests fail loudly by design
#![cfg(unix)]

#[path = "common/engine.rs"]
mod engine;

use engine::{Harness, events_of, write_mock};

use od_contracts::{FailureCategory, RunStatus, sse};
use od_runs::RunEvent;
use od_runtime::byok::{ByokConfig, ByokProtocol};
use od_runtime::def::{BYOK, KIMI, QWEN, RuntimeDef};
use od_runtime::pages::SentPage;
use od_runtime::{LaunchSpec, PermissionMode, RunOutcome};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

impl Harness {
    fn spec(&self, id: &str, def: &'static RuntimeDef, extra_env: &[(&str, &str)]) -> LaunchSpec {
        let extra = extra_env.iter().map(|(k, v)| ((*k).into(), (*v).into()));
        self.launch(id, def, extra.collect())
    }
}

fn agent_events<'a>(events: &'a [Arc<RunEvent>], kind: &str) -> Vec<&'a Value> {
    events
        .iter()
        .filter(|e| e.event == sse::AGENT && e.data["type"] == kind)
        .map(|e| &e.data)
        .collect()
}

fn agent_text(events: &[Arc<RunEvent>]) -> String {
    agent_events(events, "text_delta")
        .iter()
        .filter_map(|d| d["delta"].as_str())
        .collect()
}

/// A scripted ACP agent. Ids are fixed because the client numbers its
/// requests 1 (initialize), 2 (session/new), 3 (session/prompt).
/// `MOCK_MODE`: `ok` answers and waits for EOF; `linger` answers and never
/// exits on its own; `cancel` streams one chunk and ignores
/// `session/cancel`. `MOCK_PERM_KIND` is the kind of the permission asked.
/// `MOCK_FAIL_ONCE=<file>` answers the first `session/prompt` with a 429
/// (and creates the file), then works.
/// `MOCK_LOAD=false` says `loadSession: false` and answers `session/load`
/// like Gemini CLI 0.24 (the ACP SDK's "Method not found").
const ACP_MOCK: &str = r#"
case "$1" in --version) echo "kimi 9.9.9"; exit 0;; esac
log="$MOCK_LOG"
trap 'echo SIGTERM >> "$log"; exit 143' TERM
say() { printf '%s\n' "$1"; }
read -r l; printf "%s\n" "$l" >> "$log"
say "{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocolVersion\":1,\"agentCapabilities\":{\"loadSession\":${MOCK_LOAD:-true}}}}"
read -r l; printf "%s\n" "$l" >> "$log"
case "$MOCK_LOAD:$l" in false:*session/load*)
  say '{"jsonrpc":"2.0","id":2,"error":{"code":-32601,"message":"\"Method not found\": session/load"}}'
  while read -r l; do printf "%s\n" "$l" >> "$log"; done
  echo EOF >> "$log"
  exit 0;;
esac
say '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"sess-1"}}'
read -r l; printf "%s\n" "$l" >> "$log"
if [ -n "$MOCK_FAIL_ONCE" ] && [ ! -e "$MOCK_FAIL_ONCE" ]; then
  : > "$MOCK_FAIL_ONCE"
  say '{"jsonrpc":"2.0","id":3,"error":{"code":-32000,"message":"429 Too Many Requests: rate limit"}}'
  exit 1
fi
if [ "$MOCK_MODE" = cancel ]; then
  say '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"sess-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"working"}}}}'
  read -r l; printf "%s\n" "$l" >> "$log"
  sleep 30 & wait $!
  exit 0
fi
say '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"sess-1","update":{"sessionUpdate":"tool_call","toolCallId":"w1","title":"Write index.html","kind":"edit","status":"pending","locations":[{"path":"index.html"}]}}}'
say "{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"session/request_permission\",\"params\":{\"sessionId\":\"sess-1\",\"toolCall\":{\"toolCallId\":\"w1\",\"kind\":\"${MOCK_PERM_KIND:-edit}\",\"title\":\"Write index.html\"},\"options\":[{\"optionId\":\"once\",\"kind\":\"allow_once\"},{\"optionId\":\"always\",\"kind\":\"allow_always\"},{\"optionId\":\"no\",\"kind\":\"reject_once\"}]}}"
read -r l; printf "%s\n" "$l" >> "$log"
printf '<h1>ACP</h1>' > index.html
say '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"sess-1","update":{"sessionUpdate":"tool_call_update","toolCallId":"w1","status":"completed"}}}'
say '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"sess-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Wrote index.html."}}}}'
say '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn","usage":{"inputTokens":10,"outputTokens":5}}}'
if [ "$MOCK_MODE" = linger ]; then
  sleep 30 & wait $!
  exit 0
fi
while read -r l; do printf "%s\n" "$l" >> "$log"; done
echo EOF >> "$log"
"#;

#[tokio::test]
async fn acp_mock_agent_runs_the_whole_turn() {
    let h = Harness::new();
    write_mock(&h.mocks, "kimi", ACP_MOCK);
    let spec = h.spec("acp-ok", &KIMI, &[("MOCK_MODE", "ok")]);
    let run = spec.run.clone();
    let outcome: RunOutcome = h.engine.launch(spec).await.unwrap();
    assert_eq!(outcome.status, RunStatus::Succeeded, "{outcome:?}");
    assert_eq!(outcome.session_id.as_deref(), Some("sess-1"));
    assert_eq!(outcome.text, "Wrote index.html.");

    // initialize → session/new → session/prompt → permission reply, then
    // stdin closes (EOF) so the agent exits by itself.
    assert_eq!(
        h.log_entries(),
        [
            "initialize",
            "session/new",
            "session/prompt",
            "<response>",
            "EOF"
        ]
    );
    let frames = h.log_frames();
    assert_eq!(
        frames[1]["params"]["cwd"],
        h.project.to_string_lossy().as_ref()
    );
    assert_eq!(frames[3]["id"], 7);
    assert_eq!(frames[3]["result"]["outcome"]["optionId"], "always");

    let events = events_of(&run).await;
    let end = run.end_payload().unwrap();
    let index = h.project.join("index.html").to_string_lossy().into_owned();
    assert_eq!(end.artifact_paths, [index]);
    assert!(
        agent_events(&events, "status")
            .iter()
            .any(|s| s["label"] == "permission")
    );
}

/// An agent that says `loadSession: false` (Gemini CLI 0.24) is never sent
/// `session/load`: the next turn opens a new session with the whole
/// transcript, and the stored session counts as failed so it is replaced.
#[tokio::test]
async fn acp_agent_without_load_session_resumes_with_the_transcript() {
    let h = Harness::new();
    write_mock(&h.mocks, "kimi", ACP_MOCK);
    let mut spec = h.spec(
        "acp-no-load",
        &KIMI,
        &[("MOCK_MODE", "ok"), ("MOCK_LOAD", "false")],
    );
    spec.resume_session_id = Some("sess-old".into());
    spec.fallback_prompt = Some("Whole conversation, then: Build a landing page".into());
    let outcome = h.engine.launch(spec).await.unwrap();
    assert_eq!(outcome.status, RunStatus::Succeeded, "{outcome:?}");
    assert_eq!(outcome.session_id.as_deref(), Some("sess-1"));
    assert!(outcome.resume_failed, "{outcome:?}");
    assert!(!outcome.resumed, "{outcome:?}");
    assert_eq!(
        h.log_entries(),
        [
            "initialize",
            "session/new",
            "session/prompt",
            "<response>",
            "EOF"
        ]
    );
    let frames = h.log_frames();
    assert_eq!(
        frames[2]["params"]["prompt"][0]["text"],
        "Whole conversation, then: Build a landing page"
    );
}

/// A rate limit after the resume was dropped: the retry still sends the
/// whole transcript, not the short prompt (review of #280).
#[tokio::test]
async fn a_retry_after_a_dropped_resume_keeps_the_transcript() {
    let h = Harness::new();
    write_mock(&h.mocks, "kimi", ACP_MOCK);
    let once = h.mocks.join("failed-once");
    let once = once.to_string_lossy().into_owned();
    let mut spec = h.spec(
        "acp-no-load-429",
        &KIMI,
        &[
            ("MOCK_MODE", "ok"),
            ("MOCK_LOAD", "false"),
            ("MOCK_FAIL_ONCE", &once),
        ],
    );
    spec.resume_session_id = Some("sess-old".into());
    spec.fallback_prompt = Some("Whole conversation, then: Build a landing page".into());
    let outcome = h.engine.launch(spec).await.unwrap();
    assert_eq!(outcome.status, RunStatus::Succeeded, "{outcome:?}");
    let prompts: Vec<_> = h
        .log_frames()
        .into_iter()
        .filter(|f| f["method"] == "session/prompt")
        .collect();
    assert_eq!(prompts.len(), 2, "{prompts:?}");
    for p in &prompts {
        assert_eq!(
            p["params"]["prompt"][0]["text"],
            "Whole conversation, then: Build a landing page"
        );
    }
}

/// An agent that says `loadSession: true` still resumes its stored
/// session with the short prompt.
#[tokio::test]
async fn acp_agent_with_load_session_resumes_its_session() {
    let h = Harness::new();
    write_mock(&h.mocks, "kimi", ACP_MOCK);
    let mut spec = h.spec("acp-load", &KIMI, &[("MOCK_MODE", "ok")]);
    spec.resume_session_id = Some("sess-old".into());
    spec.fallback_prompt = Some("Whole conversation, then: Build a landing page".into());
    let outcome = h.engine.launch(spec).await.unwrap();
    assert_eq!(outcome.status, RunStatus::Succeeded, "{outcome:?}");
    assert!(outcome.resumed && !outcome.resume_failed, "{outcome:?}");
    let entries = h.log_entries();
    assert_eq!(
        entries[..3],
        ["initialize", "session/load", "session/prompt"]
    );
    let frames = h.log_frames();
    assert_eq!(frames[1]["params"]["sessionId"], "sess-old");
    assert_eq!(
        frames[2]["params"]["prompt"][0]["text"],
        "Build a landing page"
    );
}

#[tokio::test]
async fn acp_ask_mode_rejects_commands() {
    let h = Harness::new();
    write_mock(&h.mocks, "kimi", ACP_MOCK);
    let mut spec = h.spec(
        "acp-ask",
        &KIMI,
        &[("MOCK_MODE", "ok"), ("MOCK_PERM_KIND", "execute")],
    );
    spec.permission = PermissionMode::Ask;
    let outcome = h.engine.launch(spec).await.unwrap();
    assert_eq!(outcome.status, RunStatus::Succeeded);
    let frames = h.log_frames();
    assert_eq!(frames[3]["result"]["outcome"]["optionId"], "no");
}

#[tokio::test]
async fn acp_agent_that_lingers_is_stopped_after_completion() {
    let h = Harness::new();
    write_mock(&h.mocks, "kimi", ACP_MOCK);
    let spec = h.spec("acp-linger", &KIMI, &[("MOCK_MODE", "linger")]);
    let started = Instant::now();
    let outcome = h.engine.launch(spec).await.unwrap();
    assert_eq!(outcome.status, RunStatus::Succeeded, "{outcome:?}");
    assert!(started.elapsed() < Duration::from_secs(10));
    assert_eq!(h.log_entries().last().map(String::as_str), Some("SIGTERM"));
}

#[tokio::test]
async fn acp_cancel_sends_session_cancel_before_any_signal() {
    let h = Harness::new();
    write_mock(&h.mocks, "kimi", ACP_MOCK);
    let spec = h.spec("acp-cancel", &KIMI, &[("MOCK_MODE", "cancel")]);
    let run = spec.run.clone();
    let handle = h.engine.launch(spec);
    let mut sub = run.subscribe(0);
    while let Some(ev) = sub.next().await {
        if ev.event == sse::AGENT && ev.data["type"] == "text_delta" {
            break;
        }
    }
    assert!(h.engine.cancel("acp-cancel"));
    let outcome = handle.await.unwrap();
    assert_eq!(outcome.status, RunStatus::Canceled);
    assert_eq!(
        h.log_entries(),
        [
            "initialize",
            "session/new",
            "session/prompt",
            "session/cancel",
            "SIGTERM"
        ]
    );
    let frames = h.log_frames();
    assert_eq!(frames[3]["params"]["sessionId"], "sess-1");
    assert!(
        frames[3].get("id").is_none(),
        "session/cancel is a notification"
    );
}

#[tokio::test]
async fn plain_text_artifacts_become_project_files() {
    let h = Harness::new();
    write_mock(
        &h.mocks,
        "qwen",
        r#"echo "$*" > "$MOCK_LOG"
cat > /dev/null
cat <<'ANSWER'
Here is the page.
<artifact identifier="index" type="text/html" title="Landing">
<!doctype html><h1>Plain</h1>
</artifact>
<artifact title="Theme" type="text/css">body{}</artifact>
ANSWER
"#,
    );
    let spec = h.spec("plain", &QWEN, &[]);
    let run = spec.run.clone();
    let outcome = h.engine.launch(spec).await.unwrap();
    assert_eq!(outcome.status, RunStatus::Succeeded);
    assert_eq!(std::fs::read_to_string(h.log()).unwrap().trim(), "--yolo");
    assert_eq!(
        std::fs::read_to_string(h.project.join("index.html")).unwrap(),
        "\n<!doctype html><h1>Plain</h1>\n"
    );
    assert_eq!(
        std::fs::read_to_string(h.project.join("theme.css")).unwrap(),
        "body{}"
    );
    let end = run.end_payload().unwrap();
    assert_eq!(end.artifact_paths.len(), 2);
    let events = events_of(&run).await;
    let writes: Vec<&Value> = agent_events(&events, "tool_use");
    assert_eq!(writes.len(), 2);
    assert_eq!(writes[0]["name"], "Write");
}

// ------------------------------------------------------------------ BYOK

/// Serves one canned response per connection on 127.0.0.1 and returns the
/// raw requests it received.
async fn fake_provider(
    responses: Vec<(&'static str, String)>,
) -> (String, tokio::task::JoinHandle<Vec<String>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let mut requests = Vec::new();
        for (status, body) in responses {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                let n = sock.read(&mut chunk).await.unwrap();
                buf.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&buf).into_owned();
                if let Some(head_end) = text.find("\r\n\r\n") {
                    let len = text[..head_end]
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    if buf.len() >= head_end + 4 + len {
                        break;
                    }
                }
                if n == 0 {
                    break;
                }
            }
            requests.push(String::from_utf8_lossy(&buf).into_owned());
            let content_type = if status.starts_with("200") {
                "text/event-stream"
            } else {
                "application/json"
            };
            let response = format!(
                "HTTP/1.1 {status}\r\ncontent-type: {content_type}\r\nconnection: close\r\n\r\n{body}"
            );
            sock.write_all(response.as_bytes()).await.unwrap();
            sock.shutdown().await.unwrap();
        }
        requests
    });
    (format!("http://{addr}"), handle)
}

fn sse(events: &[(&str, &str)]) -> String {
    events
        .iter()
        .map(|(name, data)| format!("event: {name}\ndata: {data}\n\n"))
        .collect()
}

fn request_body(raw: &str) -> Value {
    serde_json::from_str(&raw[raw.find("\r\n\r\n").unwrap() + 4..]).unwrap()
}

fn anthropic_answer() -> String {
    sse(&[
        (
            "message_start",
            r#"{"type":"message_start","message":{"id":"msg_1","type":"message","usage":{"input_tokens":120}}}"#,
        ),
        (
            "content_block_start",
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#,
        ),
        (
            "content_block_delta",
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Here.\n<artifact identifier=\"index\" type=\"text/html\" title=\"T\">"}}"#,
        ),
        (
            "content_block_delta",
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"<!doctype html><h1>BYOK</h1>"}}"#,
        ),
        (
            "content_block_delta",
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"</artifact>"}}"#,
        ),
        (
            "content_block_stop",
            r#"{"type":"content_block_stop","index":0}"#,
        ),
        (
            "message_delta",
            r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":42}}"#,
        ),
        ("message_stop", r#"{"type":"message_stop"}"#),
    ])
}

fn byok_spec(h: &Harness, id: &str, config: ByokConfig) -> LaunchSpec {
    let mut spec = h.spec(id, &BYOK, &[]);
    spec.byok = Some(config);
    spec
}

#[tokio::test]
async fn byok_anthropic_streams_into_one_artifact_file() {
    let h = Harness::new();
    let (base, server) = fake_provider(vec![("200 OK", anthropic_answer())]).await;
    let spec = byok_spec(
        &h,
        "byok-a",
        ByokConfig {
            protocol: ByokProtocol::Anthropic,
            api_key: "sk-ant-test-0000".into(),
            base_url: Some(base),
            model: None,
            max_tokens: None,
            api_version: None,
        },
    );
    let run = spec.run.clone();
    let outcome = h.engine.launch(spec).await.unwrap();
    assert_eq!(outcome.status, RunStatus::Succeeded, "{outcome:?}");

    let requests = server.await.unwrap();
    let raw = &requests[0];
    assert!(raw.starts_with("POST /v1/messages HTTP/1.1"), "{raw}");
    let lower = raw.to_ascii_lowercase();
    assert!(lower.contains("x-api-key: sk-ant-test-0000"));
    assert!(lower.contains("anthropic-version: "));
    let body = request_body(raw);
    assert_eq!(body["model"], "claude-opus-5-5");
    assert_eq!(body["stream"], true);
    assert!(body["system"].as_str().unwrap().contains("<artifact"));
    assert_eq!(body["messages"][0]["content"], "Build a landing page");

    assert_eq!(
        std::fs::read_to_string(h.project.join("index.html")).unwrap(),
        "<!doctype html><h1>BYOK</h1>"
    );
    let end = run.end_payload().unwrap();
    assert_eq!(
        end.artifact_paths,
        [h.project.join("index.html").to_string_lossy().into_owned()]
    );
    let events = events_of(&run).await;
    assert!(agent_text(&events).starts_with("Here."));
    let usage = agent_events(&events, "usage");
    assert_eq!(usage[0]["usage"]["output_tokens"], 42);
    assert_eq!(usage[0]["usage"]["input_tokens"], 120);
    // The key never reaches the event log.
    for ev in &events {
        assert!(!ev.data.to_string().contains("sk-ant-test-0000"));
    }
}

#[tokio::test]
async fn byok_openai_compatible_streams_chat_completions() {
    let h = Harness::new();
    let chunks = [
        r#"{"choices":[{"index":0,"delta":{"role":"assistant","reasoning_content":"thinking"}}]}"#,
        r#"{"choices":[{"index":0,"delta":{"content":"<artifact identifier=\"index\" type=\"text/html\">"}}]}"#,
        r#"{"choices":[{"index":0,"delta":{"content":"<p>OAI</p></artifact>"},"finish_reason":"stop"}]}"#,
        r#"{"choices":[],"usage":{"prompt_tokens":7,"completion_tokens":3,"total_tokens":10}}"#,
        "[DONE]",
    ];
    let body: String = chunks.iter().map(|c| format!("data: {c}\n\n")).collect();
    let (base, server) = fake_provider(vec![("200 OK", body)]).await;
    let spec = byok_spec(
        &h,
        "byok-o",
        ByokConfig {
            protocol: ByokProtocol::OpenAi,
            api_key: "sk-oai-test".into(),
            base_url: Some(format!("{base}/v1")),
            model: Some("gpt-test".into()),
            max_tokens: None,
            api_version: None,
        },
    );
    let run = spec.run.clone();
    let outcome = h.engine.launch(spec).await.unwrap();
    assert_eq!(outcome.status, RunStatus::Succeeded, "{outcome:?}");
    let raw = &server.await.unwrap()[0];
    assert!(
        raw.starts_with("POST /v1/chat/completions HTTP/1.1"),
        "{raw}"
    );
    assert!(
        raw.to_ascii_lowercase()
            .contains("authorization: bearer sk-oai-test")
    );
    let body = request_body(raw);
    assert_eq!(body["model"], "gpt-test");
    assert_eq!(body["messages"][0]["role"], "system");
    assert_eq!(
        std::fs::read_to_string(h.project.join("index.html")).unwrap(),
        "<p>OAI</p>"
    );
    let events = events_of(&run).await;
    assert_eq!(agent_events(&events, "thinking_delta").len(), 1);
    assert_eq!(
        agent_events(&events, "usage")[0]["usage"]["output_tokens"],
        3
    );
}

/// An answer that stopped before its end (#660) is a failed run that says
/// why, writes nothing, and keeps what the provider counted. Each protocol,
/// each way: the output limit, and a body that just ends.
#[tokio::test]
async fn a_byok_answer_cut_short_fails_and_writes_no_file() {
    let whole =
        r#"<artifact identifier=\"index\" type=\"text/html\"><p>Half a page</p></artifact>"#;
    let half = r#"<artifact identifier=\"index\" type=\"text/html\"><p>Half a pa"#;
    let openai = |text: &str, end: &str| {
        format!(
            "data: {{\"choices\":[{{\"index\":0,\"delta\":{{\"content\":\"{text}\"}}}}]}}\n\n{end}"
        )
    };
    let anthropic = |text: &str, end: &str| {
        format!(
            "event: content_block_delta\ndata: {{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{{\"type\":\"text_delta\",\"text\":\"{text}\"}}}}\n\n{end}"
        )
    };
    let length = "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"length\"}]}\n\ndata: [DONE]\n\n";
    let stopped = "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n";
    let max_tokens = sse(&[
        (
            "message_delta",
            r#"{"type":"message_delta","delta":{"stop_reason":"max_tokens"},"usage":{"output_tokens":9}}"#,
        ),
        ("message_stop", r#"{"type":"message_stop"}"#),
    ]);
    let (o, a) = (ByokProtocol::OpenAi, ByokProtocol::Anthropic);
    let limit = Some("OUTPUT_LIMIT");
    let cut = Some("REPLY_CUT");
    for (i, (protocol, body, code)) in [
        (o, openai(half, length), limit),
        // The page closed, the model still had more to say.
        (o, openai(whole, length), limit),
        (o, openai(half, ""), cut),
        (o, openai(whole, ""), cut),
        // Says it ended well, inside the page.
        (o, openai(half, stopped), cut),
        // No `[DONE]`, as some compatible servers: whole all the same.
        (o, openai(whole, stopped), None),
        (a, anthropic(half, &max_tokens), limit),
        (a, anthropic(whole, &max_tokens), limit),
        (a, anthropic(half, ""), cut),
        (a, anthropic(whole, ""), cut),
    ]
    .into_iter()
    .enumerate()
    {
        let h = Harness::new();
        let (base, server) = fake_provider(vec![("200 OK", body)]).await;
        let config = ByokConfig {
            protocol,
            api_key: "sk-test".into(),
            base_url: Some(base),
            model: Some("m".into()),
            max_tokens: None,
            api_version: None,
        };
        let spec = byok_spec(&h, &format!("byok-cut-{i}"), config);
        let run = spec.run.clone();
        let outcome = h.engine.launch(spec).await.unwrap();
        server.await.unwrap();
        let end = run.end_payload().unwrap();
        assert_eq!(end.error_code.as_deref(), code, "{i}: {end:?}");
        assert_eq!(h.project.join("index.html").exists(), code.is_none(), "{i}");
        let events = events_of(&run).await;
        let errors: Vec<&Value> = events
            .iter()
            .filter(|e| e.event == "error")
            .map(|e| &e.data)
            .collect();
        if code.is_some() {
            assert_eq!(outcome.status, RunStatus::Failed, "{i}");
            assert!(end.retryable, "{i}");
            assert_eq!(errors.len(), 1, "{i}: {errors:?}");
            assert_eq!(errors[0]["code"].as_str(), code, "{i}");
        } else {
            assert_eq!(outcome.status, RunStatus::Succeeded, "{i}");
            assert!(errors.is_empty(), "{i}: {errors:?}");
        }
        assert_eq!(agent_events(&events, "usage").len(), 1, "{i}");
    }
}

/// A body that ends before a single word of the answer is asked again, as
/// any dropped connection.
#[tokio::test]
async fn a_byok_answer_that_never_started_is_asked_again() {
    let h = Harness::new();
    let empty = "data: {\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\"}}]}\n\n";
    let (base, server) = fake_provider(vec![
        ("200 OK", empty.to_owned()),
        ("200 OK", anthropic_answer()),
    ])
    .await;
    let config = ByokConfig {
        protocol: ByokProtocol::Anthropic,
        api_key: "sk-test".into(),
        base_url: Some(base),
        model: None,
        max_tokens: None,
        api_version: None,
    };
    let mut spec = byok_spec(&h, "byok-empty", config);
    spec.pages.left_out = vec![od_contracts::FileNotSent {
        path: "logo.png".into(),
        reason: od_contracts::NotSentReason::NotText,
    }];
    let run = spec.run.clone();
    let outcome = h.engine.launch(spec).await.unwrap();
    assert_eq!(outcome.status, RunStatus::Succeeded, "{outcome:?}");
    // Before the provider: with no second request it waits for one.
    assert!(h.project.join("index.html").exists(), "the second answer");
    // Both requests are the same: what they do not hold is said once.
    let events = events_of(&run).await;
    let told = events.iter().filter(|e| e.data["type"] == "files_not_sent");
    assert_eq!(told.count(), 1);
    assert_eq!(server.await.unwrap().len(), 2);
}

fn openai_config(base: String) -> ByokConfig {
    ByokConfig {
        protocol: ByokProtocol::OpenAi,
        api_key: "sk-test".into(),
        base_url: Some(base),
        model: Some("m".into()),
        max_tokens: None,
        api_version: None,
    }
}

const MINE: &str = "<!doctype html><h1>Mine</h1>";

/// Runs one API-key turn on a stub that answers once with `body`, over a
/// page that is there and was sent. Returns the end's `errorCode`; checks
/// that a failure says so once, can be retried, was not asked again, and
/// left the page.
async fn byok_code(
    label: &str,
    protocol: ByokProtocol,
    status: &'static str,
    body: String,
) -> Option<String> {
    let h = Harness::new();
    let page = h.project.join("index.html");
    std::fs::write(&page, MINE).unwrap();
    let (base, server) = fake_provider(vec![(status, body)]).await;
    let config = ByokConfig {
        protocol,
        ..openai_config(base)
    };
    let mut spec = byok_spec(&h, "byok-code", config);
    spec.pages.sent.push(SentPage {
        path: "index.html".into(),
        identifier: "index".into(),
        text: MINE.into(),
        ..SentPage::default()
    });
    let run = spec.run.clone();
    let outcome = h.engine.launch(spec).await.unwrap();
    assert_eq!(server.await.unwrap().len(), 1, "{label}");
    let end = run.end_payload().unwrap();
    let events = events_of(&run).await;
    let errors: Vec<&Value> = events
        .iter()
        .filter(|e| e.event == "error")
        .map(|e| &e.data)
        .collect();
    if end.error_code.is_some() {
        assert_eq!(outcome.status, RunStatus::Failed, "{label}");
        assert!(end.retryable, "{label}");
        assert_eq!(errors.len(), 1, "{label}: {errors:?}");
        assert_eq!(errors[0]["code"].as_str(), end.error_code.as_deref());
        let kept = std::fs::read_to_string(&page).unwrap();
        assert_eq!(kept, MINE, "{label}: the page stays");
    } else {
        assert_eq!(outcome.status, RunStatus::Succeeded, "{label}: {end:?}");
        assert!(errors.is_empty(), "{label}: {errors:?}");
    }
    end.error_code
}

fn openai_body(deltas: &[Value], finish: Option<&str>) -> String {
    let mut out: String = deltas
        .iter()
        .map(|d| {
            format!(
                "data: {}\n\n",
                json!({"choices": [{"index": 0, "delta": d}]})
            )
        })
        .collect();
    if let Some(finish) = finish {
        let last = json!({"choices": [{"index": 0, "delta": {}, "finish_reason": finish}]});
        out.push_str(&format!("data: {last}\n\n"));
    }
    out.push_str("data: [DONE]\n\n");
    out
}

fn anthropic_body(deltas: &[Value], stop: &str) -> String {
    let mut events: Vec<Value> = deltas
        .iter()
        .map(|d| json!({"type": "content_block_delta", "index": 0, "delta": d}))
        .collect();
    events.push(json!({"type": "message_delta", "delta": {"stop_reason": stop}, "usage": {"output_tokens": 2}}));
    events.push(json!({"type": "message_stop"}));
    events
        .iter()
        .map(|e| format!("event: {}\ndata: {e}\n\n", e["type"].as_str().unwrap()))
        .collect()
}

const PAGE: &str = "<artifact identifier=\"index\" type=\"text/html\"><p>Page</p></artifact>";

/// A block that would leave the page blank.
const BLANK: &str = "<artifact identifier=\"index\" type=\"text/html\">\n</artifact>";

/// An answer that ended well with nothing to read (#689) is a failed run
/// that says so, whatever it is made of.
#[tokio::test]
async fn a_byok_answer_with_nothing_to_read_fails() {
    let (o, a) = (ByokProtocol::OpenAi, ByokProtocol::Anthropic);
    let text = |t: &str| json!({ "content": t });
    let empty = Some("EMPTY_REPLY".to_owned());
    for (label, protocol, body, code) in [
        ("nothing", o, openai_body(&[], Some("stop")), &empty),
        ("only [DONE]", o, openai_body(&[], None), &empty),
        (
            "azure",
            ByokProtocol::Azure,
            openai_body(&[], Some("stop")),
            &empty,
        ),
        (
            "an empty text",
            o,
            openai_body(&[text("")], Some("stop")),
            &empty,
        ),
        (
            "blanks",
            o,
            openai_body(&[text(" \n"), text("\t\u{a0}\n")], Some("stop")),
            &empty,
        ),
        (
            "reasoning only",
            o,
            openai_body(
                &[json!({"reasoning_content": "Let me think"})],
                Some("stop"),
            ),
            &empty,
        ),
        (
            "thinking sent as text",
            o,
            openai_body(
                &[text("<think>Let me"), text(" think</think>\n\n")],
                Some("stop"),
            ),
            &empty,
        ),
        (
            "thinking never closed",
            o,
            openai_body(&[text("<think>Let me")], Some("stop")),
            &empty,
        ),
        (
            "only a next step",
            o,
            openai_body(
                &[text("<od-next key=\"k\" value=\"Add a footer\"/>")],
                Some("stop"),
            ),
            &empty,
        ),
        (
            "a page with nothing in it",
            o,
            openai_body(
                &[text(
                    "<artifact identifier=\"index\" type=\"text/html\">\n</artifact>",
                )],
                Some("stop"),
            ),
            &empty,
        ),
        (
            "words, then a page with nothing in it",
            o,
            openai_body(&[text("Here is the page."), text(BLANK)], Some("stop")),
            &empty,
        ),
        (
            "a page, then one with nothing in it",
            o,
            openai_body(
                &[text(PAGE), text(&BLANK.replace("index", "about"))],
                Some("stop"),
            ),
            &empty,
        ),
        (
            "thinking with no opening tag",
            o,
            openai_body(&[text("Let me think\n</think>\n\n")], Some("stop")),
            &empty,
        ),
        (
            "mistral thinking only",
            o,
            openai_body(
                &[
                    json!({"content": [{"type": "thinking", "thinking": [{"type": "text", "text": "Hm"}]}]}),
                ],
                Some("stop"),
            ),
            &empty,
        ),
        (
            "words before thinking",
            o,
            openai_body(&[text("Done. <think>Hm</think>")], Some("stop")),
            &None,
        ),
        (
            "a tool nobody gave",
            o,
            openai_body(&[], Some("tool_calls")),
            &empty,
        ),
        (
            "an unknown reason",
            o,
            openai_body(&[], Some("eos_token")),
            &empty,
        ),
        ("anthropic", a, anthropic_body(&[], "end_turn"), &empty),
        (
            "anthropic thinking only",
            a,
            anthropic_body(
                &[json!({"type": "thinking_delta", "thinking": "Hm"})],
                "end_turn",
            ),
            &empty,
        ),
        (
            "anthropic blanks",
            a,
            anthropic_body(
                &[json!({"type": "text_delta", "text": "\n\n"})],
                "pause_turn",
            ),
            &empty,
        ),
        ("a page", o, openai_body(&[text(PAGE)], Some("stop")), &None),
        (
            "a page after thinking",
            o,
            openai_body(&[text("<think>Hm</think>"), text(PAGE)], Some("stop")),
            &None,
        ),
        (
            "words",
            o,
            openai_body(&[text("Which colour?")], Some("stop")),
            &None,
        ),
        (
            "words, an unknown reason",
            o,
            openai_body(&[text(PAGE)], Some("eos_token")),
            &None,
        ),
        (
            "anthropic words, an unknown reason",
            a,
            anthropic_body(&[json!({"type": "text_delta", "text": PAGE})], "brand_new"),
            &None,
        ),
    ] {
        assert_eq!(
            &byok_code(label, protocol, "200 OK", body).await,
            code,
            "{label}"
        );
    }
}

/// Each reason a provider documents for its own stop fails the run, before
/// the first word and after a whole page (#689).
#[tokio::test]
async fn a_byok_stop_that_is_not_the_models_own_fails_with_its_cause() {
    let (o, a) = (ByokProtocol::OpenAi, ByokProtocol::Anthropic);
    for (protocol, reason, code) in [
        (o, "content_filter", "REPLY_REFUSED"),
        (o, "content_filter: PROHIBITED_CONTENT", "REPLY_REFUSED"),
        (o, "SAFETY", "REPLY_REFUSED"),
        (o, "RECITATION", "REPLY_REFUSED"),
        (o, "PROHIBITED_CONTENT", "REPLY_REFUSED"),
        (o, "BLOCKLIST", "REPLY_REFUSED"),
        (o, "SPII", "REPLY_REFUSED"),
        (o, "sensitive", "REPLY_REFUSED"),
        (ByokProtocol::Azure, "content_filter", "REPLY_REFUSED"),
        (a, "refusal", "REPLY_REFUSED"),
        (o, "MAX_TOKENS", "OUTPUT_LIMIT"),
        (o, "model_length", "OUTPUT_LIMIT"),
        (a, "model_context_window_exceeded", "OUTPUT_LIMIT"),
        (o, "error", "REPLY_CUT"),
        (o, "network_error", "REPLY_CUT"),
        (o, "insufficient_system_resource", "REPLY_CUT"),
    ] {
        for text in ["", PAGE] {
            // `a_byok_stop_by_a_provider_failure_is_asked_again`.
            if text.is_empty() && code == "REPLY_CUT" {
                continue;
            }
            let body = if protocol == a {
                anthropic_body(&[json!({"type": "text_delta", "text": text})], reason)
            } else {
                openai_body(&[json!({ "content": text })], Some(reason))
            };
            let label = format!("{reason} after {text:?}");
            let got = byok_code(&label, protocol, "200 OK", body).await;
            assert_eq!(got.as_deref(), Some(code), "{label}");
        }
    }
}

/// A provider's own failure before the first word is asked again, as a
/// dropped connection is.
#[tokio::test]
async fn a_byok_stop_by_a_provider_failure_is_asked_again() {
    for reason in ["error", "network_error", "insufficient_system_resource"] {
        let h = Harness::new();
        let page = json!({ "content": PAGE });
        let (base, server) = fake_provider(vec![
            ("200 OK", openai_body(&[], Some(reason))),
            ("200 OK", openai_body(&[page], Some("stop"))),
        ])
        .await;
        let spec = byok_spec(&h, "byok-again", openai_config(base));
        let outcome = h.engine.launch(spec).await.unwrap();
        assert_eq!(
            outcome.status,
            RunStatus::Succeeded,
            "{reason}: {outcome:?}"
        );
        assert!(h.project.join("index.html").exists(), "{reason}");
        assert_eq!(server.await.unwrap().len(), 2, "{reason}");
    }
}

/// Mistral sends a list of parts while the model thinks: its thoughts, and
/// the first words of the answer.
#[tokio::test]
async fn a_byok_answer_in_parts_is_read_whole() {
    let h = Harness::new();
    let thought = json!({"type": "thinking", "thinking": [{"type": "text", "text": "Hm"}]});
    let body = openai_body(
        &[
            json!({"content": [thought, {"type": "text", "text": "Which "}]}),
            json!({"content": "colour?"}),
        ],
        Some("stop"),
    );
    let (base, server) = fake_provider(vec![("200 OK", body)]).await;
    let spec = byok_spec(&h, "byok-parts", openai_config(base));
    let run = spec.run.clone();
    let outcome = h.engine.launch(spec).await.unwrap();
    server.await.unwrap();
    assert_eq!(outcome.status, RunStatus::Succeeded, "{outcome:?}");
    assert_eq!(outcome.text, "Which colour?");
    let events = events_of(&run).await;
    let thoughts = agent_events(&events, "thinking_delta");
    assert_eq!(thoughts[0]["delta"], "Hm");
}

/// OpenAI gives a refusal its own field and may end it with `stop`; Azure
/// refuses a prompt with an HTTP error, a gateway inside the stream. The
/// words of a refusal reach the chat.
#[tokio::test]
async fn a_byok_refusal_is_known_however_it_comes() {
    let refused = Some("REPLY_REFUSED".to_owned());
    let filter = json!({"error": {"code": "content_filter", "message": "The prompt was filtered"}});
    // Moonshot has no `code`.
    let moonshot = json!({"error": {"type": "content_filter", "message": "Considered high risk"}});
    // The HTTP status is in `code`, as for a key that may not use the model.
    let openrouter = |kind: &str| {
        json!({
            "error": {"code": 403, "message": "Flagged", "metadata": {"error_type": kind}},
            "choices": [{"index": 0, "delta": {"content": ""}, "finish_reason": "error"}],
        })
    };
    for (label, status, body) in [
        (
            "field",
            "200 OK",
            openai_body(&[json!({"refusal": "I cannot"})], Some("stop")),
        ),
        ("in the stream", "200 OK", format!("data: {filter}\n\n")),
        ("HTTP", "400 Bad Request", filter.to_string()),
        (
            "OpenRouter HTTP",
            "403 Forbidden",
            openrouter("content_policy_violation").to_string(),
        ),
        (
            "OpenRouter in the stream",
            "200 OK",
            format!("data: {}\n\n", openrouter("refusal")),
        ),
        ("Moonshot HTTP", "400 Bad Request", moonshot.to_string()),
        (
            "Moonshot in the stream",
            "200 OK",
            format!("data: {moonshot}\n\n"),
        ),
    ] {
        let got = byok_code(label, ByokProtocol::OpenAi, status, body).await;
        assert_eq!(got, refused, "{label}");
    }
    // The same host asked as Anthropic is.
    let mut event = moonshot;
    event["type"] = json!("error");
    let body = format!("event: error\ndata: {event}\n\n");
    let got = byok_code("Anthropic", ByokProtocol::Anthropic, "200 OK", body).await;
    assert_eq!(got, refused, "Anthropic in the stream");

    // Any other error has its own cause, and the provider's words.
    let bad = json!({"error": {"type": "invalid_request_error", "message": "Bad model"}});
    for (status, body, says, code) in [
        (
            "403 Forbidden",
            openrouter("permission_denied"),
            "rejected the API key",
            "PROVIDER_DENIED",
        ),
        ("400 Bad Request", bad, "Bad model", "PROVIDER_REQUEST"),
    ] {
        let h = Harness::new();
        let (base, server) = fake_provider(vec![(status, body.to_string())]).await;
        let spec = byok_spec(&h, "byok-denied", openai_config(base));
        let run = spec.run.clone();
        h.engine.launch(spec).await.unwrap();
        server.await.unwrap();
        let end = run.end_payload().unwrap();
        assert_eq!(end.error_code.as_deref(), Some(code), "{status}");
        assert!(end.error.unwrap().contains(says));
    }

    let h = Harness::new();
    let body = openai_body(&[json!({"refusal": "I cannot help"})], Some("stop"));
    let (base, server) = fake_provider(vec![("200 OK", body)]).await;
    let spec = byok_spec(&h, "byok-refusal", openai_config(base));
    let run = spec.run.clone();
    let outcome = h.engine.launch(spec).await.unwrap();
    server.await.unwrap();
    assert_eq!(outcome.text, "I cannot help");
    assert_eq!(agent_text(&events_of(&run).await), "I cannot help");
}

/// Each way a provider fails has a code the UI words (#706), and what the
/// provider said as a detail. The key is in none of what a run stores, though
/// the provider repeats it, or the address holds it.
#[tokio::test]
async fn a_byok_provider_failure_says_its_cause_and_never_the_key() {
    const KEY: &str = "sk-key-of-the-user";
    let page = openai_body(&[json!({ "content": PAGE })], None);
    let in_stream = |error: Value| format!("data: {}\n\n", json!({ "error": error }));
    let bad_key = json!({"error": {"message": format!("Incorrect API key: {KEY}")}}).to_string();
    let limited = json!({"error": {"message": "Slow down"}}).to_string();
    // `None`: no server listens. The last is what the UI shows as a detail.
    type Answers = Option<Vec<(&'static str, String)>>;
    let gemini = json!([{"error": {"code": 400, "message": "Please pass a valid API key"}}]);
    let broke = json!({"error": {"type": "billing_error", "message": "Add credit"}});
    let cases: [(&str, Answers, &str, &str); 10] = [
        (
            "wrong key, as Gemini says it",
            Some(vec![("400 Bad Request", gemini.to_string())]),
            "PROVIDER_KEY",
            "HTTP 400: Please pass a valid API key",
        ),
        (
            "no credit",
            Some(vec![("400 Bad Request", broke.to_string())]),
            "PROVIDER_CREDIT",
            "HTTP 400: Add credit",
        ),
        (
            "no server",
            None,
            "PROVIDER_UNREACHABLE",
            "http://127.0.0.1:1",
        ),
        (
            "cut in the middle",
            // It promises more than it sends.
            Some(vec![(
                "200 OK\r\ncontent-length: 99999",
                page.replace("data: [DONE]\n\n", ""),
            )]),
            "PROVIDER_LOST",
            "",
        ),
        (
            "wrong key",
            Some(vec![("401 Unauthorized", bad_key)]),
            "PROVIDER_KEY",
            "HTTP 401: Incorrect API key: ***",
        ),
        (
            "not allowed",
            Some(vec![("403 Forbidden", String::new())]),
            "PROVIDER_DENIED",
            "HTTP 403",
        ),
        (
            "too many requests",
            Some(vec![("429 Too Many Requests", limited); 2]),
            "PROVIDER_LIMIT",
            "HTTP 429: Slow down",
        ),
        (
            "bad gateway",
            Some(vec![
                (
                    "502 Bad Gateway",
                    "<html>bad gateway</html>".to_owned()
                );
                2
            ]),
            "PROVIDER_DOWN",
            "HTTP 502: <html>bad gateway</html>",
        ),
        (
            "no such model",
            Some(vec![(
                "404 Not Found",
                r#"{"error":"no model x"}"#.to_owned(),
            )]),
            "PROVIDER_REQUEST",
            "HTTP 404: no model x",
        ),
        (
            "wrong key in the stream",
            Some(vec![(
                "200 OK",
                in_stream(json!({"code": "invalid_api_key", "message": format!("No: {KEY}")})),
            )]),
            "PROVIDER_KEY",
            "No: ***",
        ),
    ];
    for (label, responses, code, detail) in cases {
        let h = Harness::new();
        let (base, server) = match responses {
            Some(responses) => {
                let (base, server) = fake_provider(responses).await;
                (base, Some(server))
            }
            None => (format!("http://me:{KEY}@127.0.0.1:1/{KEY}"), None),
        };
        let config = ByokConfig {
            api_key: KEY.into(),
            ..openai_config(base)
        };
        let spec = byok_spec(&h, "byok-fails", config);
        let run = spec.run.clone();
        let outcome = h.engine.launch(spec).await.unwrap();
        if let Some(server) = server {
            server.await.unwrap();
        }
        assert_eq!(outcome.status, RunStatus::Failed, "{label}");
        let end = run.end_payload().unwrap();
        assert_eq!(end.error_code.as_deref(), Some(code), "{label}");
        let want: &[&str] = if detail.is_empty() { &[] } else { &[detail] };
        assert_eq!(end.error_params, want, "{label}");
        assert!(end.error.is_some_and(|e| !e.is_empty()), "{label}");
        for event in events_of(&run).await {
            let stored = event.data.to_string();
            assert!(!stored.contains(KEY), "{label}: {} {stored}", event.event);
        }
    }
}

/// A provider that takes the request and then says nothing.
#[tokio::test]
async fn a_byok_provider_that_stays_silent_says_for_how_long() {
    let mut h = Harness::new();
    let mut config = (*h.engine.config()).clone();
    config.idle_timeout = Some(std::time::Duration::from_secs(1));
    h.engine = od_runtime::RunEngine::new(config);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let spec = byok_spec(&h, "byok-silent", openai_config(base));
    let run = spec.run.clone();
    let outcome = h.engine.launch(spec).await.unwrap();
    assert_eq!(outcome.failure_category, Some(FailureCategory::Timeout));
    let end = run.end_payload().unwrap();
    assert_eq!(end.error_code.as_deref(), Some("PROVIDER_SILENT"));
    assert_eq!(end.error_params, ["1"]);
    // Told once, with its code (`finish` tells a timeout that has none).
    let events = events_of(&run).await;
    let errors: Vec<&Value> = events
        .iter()
        .filter(|e| e.event == "error")
        .map(|e| &e.data)
        .collect();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0]["code"], "PROVIDER_SILENT");
}

#[tokio::test]
async fn byok_azure_streams_from_a_deployment() {
    let h = Harness::new();
    let chunks = [
        r#"{"choices":[{"index":0,"delta":{"content":"<artifact identifier=\"index\" type=\"text/html\"><p>Azure</p></artifact>"},"finish_reason":"stop"}]}"#,
        "[DONE]",
    ];
    let body: String = chunks.iter().map(|c| format!("data: {c}\n\n")).collect();
    let (base, server) = fake_provider(vec![("200 OK", body)]).await;
    let spec = byok_spec(
        &h,
        "byok-az",
        ByokConfig {
            protocol: ByokProtocol::Azure,
            api_key: "az-test-key".into(),
            base_url: Some(base.clone()),
            model: Some("design-gpt".into()),
            max_tokens: None,
            api_version: Some("2025-01-01-preview".into()),
        },
    );
    let outcome = h.engine.launch(spec).await.unwrap();
    assert_eq!(outcome.status, RunStatus::Succeeded, "{outcome:?}");
    let raw = &server.await.unwrap()[0];
    assert!(
        raw.starts_with(
            "POST /openai/deployments/design-gpt/chat/completions?api-version=2025-01-01-preview HTTP/1.1"
        ),
        "{raw}"
    );
    let lower = raw.to_ascii_lowercase();
    assert!(lower.contains("api-key: az-test-key"), "{raw}");
    assert!(
        !lower.contains("authorization:"),
        "Azure keys go in api-key only"
    );
    assert!(request_body(raw).get("model").is_none());
    assert_eq!(
        std::fs::read_to_string(h.project.join("index.html")).unwrap(),
        "<p>Azure</p>"
    );
}

#[tokio::test]
async fn byok_azure_without_an_endpoint_fails_at_once() {
    let h = Harness::new();
    let spec = byok_spec(
        &h,
        "byok-az-none",
        ByokConfig {
            protocol: ByokProtocol::Azure,
            api_key: "az-test-key".into(),
            base_url: None,
            model: Some("design-gpt".into()),
            max_tokens: None,
            api_version: None,
        },
    );
    let run = spec.run.clone();
    let started = std::time::Instant::now();
    let outcome = h.engine.launch(spec).await.unwrap();
    assert_eq!(outcome.status, RunStatus::Failed);
    assert_eq!(outcome.failure_category, Some(FailureCategory::AgentError));
    let code = run.end_payload().unwrap().error_code;
    assert_eq!(code.as_deref(), Some("PROVIDER_NO_ADDRESS"));
    assert!(
        started.elapsed() < std::time::Duration::from_secs(1),
        "no retries"
    );
}

#[tokio::test]
async fn byok_rejected_key_fails_without_retry() {
    let h = Harness::new();
    let (base, server) = fake_provider(vec![(
        "401 Unauthorized",
        r#"{"type":"error","error":{"type":"authentication_error","message":"invalid x-api-key"}}"#
            .to_owned(),
    )])
    .await;
    let spec = byok_spec(
        &h,
        "byok-401",
        ByokConfig {
            protocol: ByokProtocol::Anthropic,
            api_key: "sk-bad".into(),
            base_url: Some(base),
            model: None,
            max_tokens: None,
            api_version: None,
        },
    );
    let run = spec.run.clone();
    let outcome = h.engine.launch(spec).await.unwrap();
    assert_eq!(outcome.status, RunStatus::Failed);
    assert_eq!(outcome.failure_category, Some(FailureCategory::AgentError));
    assert_eq!(server.await.unwrap().len(), 1);
    let events = events_of(&run).await;
    let errors: Vec<&Arc<RunEvent>> = events.iter().filter(|e| e.event == sse::ERROR).collect();
    assert_eq!(errors.len(), 1);
    let message = errors[0].data["message"].as_str().unwrap();
    assert!(message.contains("rejected the API key"), "{message}");
    assert!(message.contains("invalid x-api-key"));
    assert!(!h.project.join("index.html").exists());
}

#[tokio::test]
async fn byok_transient_error_is_retried_once() {
    let h = Harness::new();
    let (base, server) = fake_provider(vec![
        (
            "529 Overloaded",
            r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#
                .to_owned(),
        ),
        ("200 OK", anthropic_answer()),
    ])
    .await;
    let spec = byok_spec(
        &h,
        "byok-retry",
        ByokConfig {
            protocol: ByokProtocol::Anthropic,
            api_key: "k".into(),
            base_url: Some(base),
            model: Some("claude-sonnet-5-5".into()),
            max_tokens: Some(1000),
            api_version: None,
        },
    );
    let run = spec.run.clone();
    let outcome = h.engine.launch(spec).await.unwrap();
    assert_eq!(outcome.status, RunStatus::Succeeded, "{outcome:?}");
    let requests = server.await.unwrap();
    assert_eq!(requests.len(), 2);
    assert_eq!(request_body(&requests[1])["model"], "claude-sonnet-5-5");
    assert_eq!(request_body(&requests[1])["max_tokens"], 1000);
    let events = events_of(&run).await;
    assert!(events.iter().any(|e| e.event == sse::RUN_RETRY_ATTEMPTED));
    assert!(
        !events.iter().any(|e| e.event == sse::ERROR),
        "a retried attempt's error is not shown"
    );
}

#[tokio::test]
async fn byok_without_a_key_fails_fast() {
    let h = Harness::new();
    let spec = h.spec("byok-none", &BYOK, &[]);
    let outcome = h.engine.launch(spec).await.unwrap();
    assert_eq!(outcome.status, RunStatus::Failed);
    assert_eq!(outcome.failure_category, Some(FailureCategory::SpawnFailed));
}

// ------------------------------------------------------------ spec L4

#[tokio::test]
async fn files_written_by_shell_commands_join_the_turn() {
    let h = Harness::new();
    std::fs::write(h.project.join("notes.txt"), "old").unwrap();
    std::fs::write(h.project.join("same.txt"), "same").unwrap();
    // The agent renders with ffmpeg / python / cp: no Write tool for these.
    write_mock(
        &h.mocks,
        "qwen",
        r#"cat > /dev/null
mkdir -p renders node_modules/pkg .hidden
printf 'mp4' > renders/clip.mp4
printf 'png' > poster.png
printf 'longer text' > notes.txt
printf 'x' > node_modules/pkg/a.js
printf 'x' > .hidden/b
cat <<'ANSWER'
Done.
<artifact identifier="index" type="text/html" title="Landing">
<h1>Hi</h1>
</artifact>
ANSWER
"#,
    );
    let mut spec = h.spec("shell-files", &QWEN, &[]);
    spec.project_id = Some("p1".into());
    let run = spec.run.clone();
    let outcome = h.engine.launch(spec).await.unwrap();
    assert_eq!(outcome.status, RunStatus::Succeeded);
    let events = events_of(&run).await;
    let uses: Vec<(String, String)> = agent_events(&events, "tool_use")
        .iter()
        .map(|u| {
            let path = u["input"]["file_path"].as_str().unwrap();
            let rel = Path::new(path)
                .strip_prefix(&h.project)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            (u["name"].as_str().unwrap().to_owned(), rel)
        })
        .collect();
    let named = |name: &str, rel: &str| (name.to_owned(), rel.to_owned());
    assert_eq!(
        uses,
        [
            // The artifact the engine wrote is listed once, by its own Write.
            named("Write", "index.html"),
            // Renders and images first, then the rest.
            named("Write", "poster.png"),
            named("Write", "renders/clip.mp4"),
            named("Edit", "notes.txt"),
        ]
    );
    let results = agent_events(&events, "tool_result");
    assert_eq!(results.len(), uses.len());
    assert!(
        results
            .iter()
            .all(|r| r["isError"] != true && r["is_error"] != true)
    );
    // The events land before `end`, so the stored turn keeps them.
    assert_eq!(events.last().unwrap().event, sse::END);
    // The run's written files take them in too, so the deliverable check
    // sees them (QA-035).
    let end = run.end_payload().unwrap();
    for rel in ["renders/clip.mp4", "poster.png", "notes.txt"] {
        let abs = h.project.join(rel).to_string_lossy().into_owned();
        assert!(
            end.artifact_paths.contains(&abs),
            "{abs} not in {:?}",
            end.artifact_paths
        );
    }
}

#[tokio::test]
async fn runs_outside_a_project_do_not_compare_files() {
    let h = Harness::new();
    write_mock(
        &h.mocks,
        "qwen",
        "cat > /dev/null\nprintf 'mp4' > clip.mp4\necho done\n",
    );
    let spec = h.spec("no-project", &QWEN, &[]);
    let run = spec.run.clone();
    let outcome = h.engine.launch(spec).await.unwrap();
    assert_eq!(outcome.status, RunStatus::Succeeded);
    assert!(agent_events(&events_of(&run).await, "tool_use").is_empty());
}

#[tokio::test]
async fn a_thousand_shell_frames_are_one_row() {
    // The film rendered next to its frames keeps a row that opens.
    let h = Harness::new();
    write_mock(
        &h.mocks,
        "qwen",
        r#"cat > /dev/null
mkdir -p frames
# Shell builtins only: a `$(printf …)` per frame forks 1000 times, which on
# a loaded machine outlasts the 5 s idle timeout with nothing printed.
for a in 0 1 2 3 4 5 6 7 8 9; do for b in 0 1 2 3 4 5 6 7 8 9; do for c in 0 1 2 3 4 5 6 7 8 9; do
  : > "frames/0$a$b$c.png"
done; done; done
printf 'mp4' > frames/film.mp4
echo done
"#,
    );
    let mut spec = h.spec("frames", &QWEN, &[]);
    spec.project_id = Some("p1".into());
    let run = spec.run.clone();
    let outcome = h.engine.launch(spec).await.unwrap();
    assert_eq!(outcome.status, RunStatus::Succeeded);
    assert_eq!(
        std::fs::read_dir(h.project.join("frames")).unwrap().count(),
        1001
    );
    let events = events_of(&run).await;
    let uses = agent_events(&events, "tool_use");
    assert_eq!(uses.len(), 2, "{uses:?}");
    assert!(
        uses[0]["input"]["file_path"]
            .as_str()
            .unwrap()
            .ends_with("frames/film.mp4")
    );
    assert!(
        uses[1]["input"]["file_path"]
            .as_str()
            .unwrap()
            .ends_with("frames/")
    );
    assert_eq!(uses[1]["input"]["files"], 1000);
    assert_eq!(agent_events(&events, "tool_result").len(), 2);
}
