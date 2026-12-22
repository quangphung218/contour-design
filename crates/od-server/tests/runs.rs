//! Run engine end to end through HTTP + SSE with mock CLIs (spec 5.7 M2).
//! No test calls a real `claude` or `codex`: shell mocks sit first on PATH.

#![allow(clippy::unwrap_used)] // tests fail loudly by design
#![cfg_attr(not(unix), allow(dead_code, unused_imports))] // helpers of the `sh` mock tests

use crate::common;

use common::*;
use od_contracts::{AgentEvent, RunStatus, sse};
use od_runtime::parse::{ClaudeParser, parse_all};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

fn claude_hello(log: &std::path::Path) -> String {
    let log = log.display();
    format!(
        r#"{PROBES}
echo "$*" >> "{log}/argv.log"
{PARSE_SESSION}
IFS= read -r line
printf '%s\n' "$line" >> "{log}/prompts.log"
printf '{{"type":"system","subtype":"init","session_id":"%s","model":"mock"}}\n' "$sid"
printf '{{"type":"assistant","message":{{"id":"m-%s","content":[{{"type":"text","text":"hello"}}]}}}}\n' "$$"
printf '{{"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn","usage":{{"input_tokens":1}}}}\n'
cat >/dev/null
"#
    )
}

fn argv_lines(d: &Daemon) -> Vec<String> {
    std::fs::read_to_string(d.mocks.join("argv.log"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

fn flag_value(argv: &str, flag: &str) -> Option<String> {
    let parts: Vec<&str> = argv.split_whitespace().collect();
    parts
        .windows(2)
        .find(|w| w[0] == flag)
        .map(|w| w[1].to_owned())
}

#[cfg(unix)] // the mock agent is a `sh` script
#[tokio::test]
async fn second_turn_resumes_and_a_model_change_does_not() {
    let d = daemon().await;
    write_mock(&d.mocks, "claude", &claude_hello(&d.mocks));
    let (project, conversation) = d.project().await;
    let body = |msg: &str, model: &str| {
        json!({"agentId": "claude", "projectId": project, "conversationId": conversation,
               "message": msg, "model": model})
    };

    let first = d.start(body("make a landing page", "sonnet")).await;
    assert!(!first.resumed);
    let events = d.events(&first.run_id, None).await;
    assert_eq!(end_of(&events)["status"], "succeeded");
    d.settled_messages(&project, &conversation).await;

    let second = d.start(body("make it blue", "sonnet")).await;
    assert!(second.resumed);
    assert_eq!(
        end_of(&d.events(&second.run_id, None).await)["status"],
        "succeeded"
    );
    d.settled_messages(&project, &conversation).await;

    let third = d.start(body("now in opus", "opus")).await;
    assert!(!third.resumed);
    assert_eq!(
        end_of(&d.events(&third.run_id, None).await)["status"],
        "succeeded"
    );
    let messages = d.settled_messages(&project, &conversation).await;

    let argv = argv_lines(&d);
    assert_eq!(argv.len(), 3, "{argv:?}");
    let first_session = flag_value(&argv[0], "--session-id").unwrap();
    assert!(flag_value(&argv[0], "--resume").is_none());
    assert_eq!(
        flag_value(&argv[1], "--resume"),
        Some(first_session.clone())
    );
    assert!(flag_value(&argv[1], "--session-id").is_none());
    assert!(flag_value(&argv[2], "--resume").is_none());
    let third_session = flag_value(&argv[2], "--session-id").unwrap();
    assert_ne!(third_session, first_session);
    assert_eq!(flag_value(&argv[2], "--model").as_deref(), Some("opus"));
    for a in &argv {
        assert!(a.contains("--include-partial-messages"), "{a}");
        assert_eq!(
            flag_value(a, "--permission-mode").as_deref(),
            Some("bypassPermissions")
        );
    }

    // Turn 2 continues the session: no instructions, no transcript.
    // Turn 3 starts fresh: instructions plus the transcript so far.
    let prompts: Vec<Value> = std::fs::read_to_string(d.mocks.join("prompts.log"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let text = |i: usize| {
        prompts[i]["message"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert!(text(0).starts_with("# Instructions (read first)"));
    // Only the turn's own protocol (its key is new each turn) and the request.
    assert!(
        text(1).starts_with("# Follow-up suggestions\n\n"),
        "{}",
        text(1)
    );
    assert!(text(1).ends_with("\n\n---\n# User request\n\nmake it blue"));
    assert!(!text(1).contains("# Instructions") && !text(1).contains("# Conversation so far"));
    assert!(text(2).starts_with("# Instructions (read first)"));
    assert!(
        text(2).contains(
            "# Conversation so far\n\n## user\nmake a landing page\n\n## assistant\nhello"
        )
    );

    // Messages persisted with their events, folded from batches.
    assert_eq!(messages.len(), 6);
    assert_eq!(messages[1]["role"], "assistant");
    assert_eq!(messages[1]["content"], "hello");
    assert_eq!(messages[1]["runStatus"], "succeeded");
    assert!(
        messages[1]["events"]
            .as_array()
            .is_some_and(|e| !e.is_empty())
    );
}

/// A keep turn's row (#602 PR 7a) tells the agent nothing: the next turn
/// still resumes the agent's session (the row is not the resume key), and
/// a turn that starts afresh gets a transcript without it.
#[cfg(unix)] // the mock agent is a `sh` script
#[tokio::test]
async fn a_keep_row_tells_the_agent_nothing_and_keeps_its_session() {
    let d = daemon().await;
    write_mock(&d.mocks, "claude", &claude_hello(&d.mocks));
    let (project, conversation) = d.project().await;
    let body = |msg: &str, model: &str| {
        json!({"agentId": "claude", "projectId": project, "conversationId": conversation,
               "message": msg, "model": model})
    };
    let first = d.start(body("make a landing page", "sonnet")).await;
    d.events(&first.run_id, None).await;
    d.settled_messages(&project, &conversation).await;
    let kept = od_contracts::MessageKeep {
        run_id: first.run_id.clone(),
        side: od_contracts::TurnSide::Before,
        written: 1,
        left: 0,
    };
    d.state
        .store
        .add_keep_message(&conversation, "keep-1", "Kept the project as it was", &kept)
        .unwrap();

    let second = d.start(body("make it blue", "sonnet")).await;
    assert!(second.resumed, "the keep row broke the agent's session");
    d.events(&second.run_id, None).await;
    d.settled_messages(&project, &conversation).await;
    let third = d.start(body("now in opus", "opus")).await;
    assert!(!third.resumed);
    d.events(&third.run_id, None).await;

    let prompts: Vec<Value> = std::fs::read_to_string(d.mocks.join("prompts.log"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let text = |i: usize| {
        prompts[i]["message"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    for i in [1, 2] {
        assert!(!text(i).contains("Kept the project"), "{}", text(i));
    }
    assert!(
        text(2).contains(
            "# Conversation so far\n\n## user\nmake a landing page\n\n## assistant\nhello\n\n## user\nmake it blue"
        ),
        "{}",
        text(2)
    );
}

#[cfg(unix)] // the mock agent is a `sh` script
#[tokio::test]
async fn sse_reconnect_with_last_event_id_has_no_gap_or_duplicate() {
    let d = daemon().await;
    write_mock(
        &d.mocks,
        "claude",
        &format!(
            r#"{PROBES}
IFS= read -r line
i=0
while [ $i -lt 60 ]; do
  printf '{{"type":"assistant","message":{{"id":"m%s","content":[{{"type":"text","text":"t%s"}}]}}}}\n' $i $i
  i=$((i+1))
  sleep 0.01
done
printf '{{"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn"}}\n'
cat >/dev/null
"#
        ),
    );
    let (project, _) = d.project().await;
    let run = d
        .start(json!({"agentId": "claude", "projectId": project, "message": "go"}))
        .await;
    // Disconnect at k while the run is live…
    let k = 12;
    let mut first = d.stream(&run.run_id, None).await;
    let mut seen = Vec::new();
    while let Some(ev) = first.next().await {
        seen.push(ev.id);
        if ev.id == k {
            break;
        }
    }
    drop(first);
    // …reconnect with Last-Event-ID: k.
    let rest = d.events(&run.run_id, Some(k)).await;
    assert_eq!(rest.first().map(|e| e.id), Some(k + 1));
    seen.extend(rest.iter().map(|e| e.id));
    let last = rest.last().unwrap().id;
    assert_eq!(seen, (1..=last).collect::<Vec<_>>());
    assert_eq!(end_of(&rest)["status"], "succeeded");
    let texts: Vec<String> = agent_payloads(&d.events(&run.run_id, None).await)
        .iter()
        .filter(|p| p["type"] == "text_delta")
        .map(|p| p["delta"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(texts.len(), 60);

    // `?after=N` is the same cursor; a finished run replays and closes.
    let res = d
        .http
        .get(format!(
            "{}/api/runs/{}/events?after={}",
            d.base,
            run.run_id,
            last - 2
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(
        res.headers()["cache-control"].to_str().unwrap(),
        "no-cache, no-transform"
    );
    assert_eq!(res.headers()["x-accel-buffering"].to_str().unwrap(), "no");
    let tail = d.events(&run.run_id, Some(last - 2)).await;
    assert_eq!(
        tail.iter().map(|e| e.id).collect::<Vec<_>>(),
        [last - 1, last]
    );
}

#[cfg(unix)] // the mock agent is a `sh` script
#[tokio::test]
async fn cancel_kills_the_whole_tree_within_3_5_s() {
    let d = daemon().await;
    let pids = d.mocks.join("pids");
    // Ignores SIGTERM (so does everything it spawns): the engine must
    // escalate to SIGKILL on the whole process group.
    write_mock(
        &d.mocks,
        "claude",
        &format!(
            r#"{PROBES}
trap '' TERM
IFS= read -r line
sleep 300 &
echo $! >> "{pids}"
sh -c 'sleep 300 & echo $! >> "{pids}"; wait' &
echo $! >> "{pids}"
echo $$ >> "{pids}"
printf '{{"type":"system","subtype":"init","session_id":"s","model":"mock"}}\n'
wait
"#,
            pids = pids.display()
        ),
    );
    let (project, _) = d.project().await;
    let run = d
        .start(json!({"agentId": "claude", "projectId": project, "message": "go"}))
        .await;
    let mut reader = d.stream(&run.run_id, None).await;
    // Wait until the agent is up and has spawned its children.
    while let Some(ev) = reader.next().await {
        if ev.event == "agent" && ev.data["type"] == "status" {
            break;
        }
    }
    for _ in 0..100 {
        if std::fs::read_to_string(&pids)
            .unwrap_or_default()
            .lines()
            .count()
            >= 4
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let pids: Vec<u32> = std::fs::read_to_string(&pids)
        .unwrap()
        .lines()
        .map(|l| l.trim().parse().unwrap())
        .collect();
    assert_eq!(pids.len(), 4);
    assert!(pids.iter().all(|p| pid_alive(*p)));

    let started = Instant::now();
    let res = d
        .post(&format!("/api/runs/{}/cancel", run.run_id), &json!({}))
        .await;
    assert_eq!(res.status().as_u16(), 200);
    // A canceled run takes no more input, even before it has exited.
    let res = d
        .post(
            &format!("/api/runs/{}/steer", run.run_id),
            &json!({"message": "x"}),
        )
        .await;
    assert_eq!(res.status().as_u16(), 409);
    let body: Value = res.json().await.unwrap();
    assert_eq!(body["error"]["code"], "RUN_TERMINAL");
    let mut end = None;
    while let Some(ev) = reader.next().await {
        if ev.event == "end" {
            end = Some(ev.data);
        }
    }
    while pids.iter().any(|p| pid_alive(*p)) && started.elapsed() < Duration::from_secs(5) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let elapsed = started.elapsed();
    assert!(
        pids.iter().all(|p| !pid_alive(*p)),
        "survivors after {elapsed:?}"
    );
    assert!(
        elapsed <= Duration::from_millis(3500),
        "tree died after {elapsed:?}"
    );
    assert_eq!(end.unwrap()["status"], "canceled");
}

#[cfg(unix)] // the mock agent is a `sh` script
#[tokio::test]
async fn steer_reaches_open_stdin_and_is_409_once_it_closed() {
    let d = daemon().await;
    // Turn 1 waits for a steer line, echoes it, ends the turn, then lingers
    // after stdin closes so the run is still alive.
    write_mock(
        &d.mocks,
        "claude",
        &format!(
            r#"{PROBES}
IFS= read -r line
printf '{{"type":"system","subtype":"init","session_id":"s","model":"mock"}}\n'
printf '{{"type":"stream_event","event":{{"type":"message_start","message":{{"id":"m0"}}}}}}\n'
printf '{{"type":"stream_event","event":{{"type":"message_delta","delta":{{"stop_reason":"tool_use"}}}}}}\n'
IFS= read -r steer
case "$steer" in *"also add a footer"*) t="steered";; *) t="other";; esac
printf '{{"type":"assistant","message":{{"id":"m1","content":[{{"type":"text","text":"%s"}}]}}}}\n' "$t"
printf '{{"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn"}}\n'
cat >/dev/null
sleep 2
"#
        ),
    );
    let (project, _) = d.project().await;
    let run = d
        .start(json!({"agentId": "claude", "projectId": project, "message": "go"}))
        .await;
    let mut reader = d.stream(&run.run_id, None).await;
    // A `tool_use` turn boundary must leave stdin open.
    while let Some(ev) = reader.next().await {
        if ev.event == "agent" && ev.data["type"] == "turn_end" {
            assert_eq!(ev.data["stopReason"], "tool_use");
            break;
        }
    }
    let steer = |msg: &'static str| {
        let d = &d;
        let id = run.run_id.clone();
        async move {
            d.post(&format!("/api/runs/{id}/steer"), &json!({"message": msg}))
                .await
        }
    };
    assert_eq!(steer("also add a footer").await.status().as_u16(), 202);
    let mut saw = false;
    while let Some(ev) = reader.next().await {
        if ev.event == "agent" && ev.data["type"] == "text_delta" {
            assert_eq!(ev.data["delta"], "steered");
        }
        if ev.event == "agent" && ev.data["type"] == "usage" {
            saw = true;
            break;
        }
    }
    assert!(saw);
    // The turn ended, the engine closed stdin; the process still runs.
    let res = steer("one more thing").await;
    assert_eq!(res.status().as_u16(), 409);
    let body: Value = res.json().await.unwrap();
    assert_eq!(body["error"]["code"], "STDIN_CLOSED");
    assert_eq!(body["error"]["message"], "stdin_closed");
    while reader.next().await.is_some() {}
    // After the end: run_terminal.
    let res = steer("too late").await;
    assert_eq!(res.status().as_u16(), 409);
    let body: Value = res.json().await.unwrap();
    assert_eq!(body["error"]["code"], "RUN_TERMINAL");
}

fn codex_mock(d: &Daemon) -> String {
    let fixture = fixture("codex/turn-exec-json.jsonl");
    format!(
        r#"{PROBES}
echo "$*" >> "{log}/argv.log"
cat > "{log}/codex-prompt.txt"
case "$(cat "{log}/codex-prompt.txt")" in *linger*) sleep 1;; esac
cat "{fixture}"
"#,
        log = d.mocks.display(),
        fixture = fixture.display()
    )
}

#[cfg(unix)] // the mock agent is a `sh` script
#[tokio::test]
async fn codex_command_execution_streams_as_bash_tool_use_and_result() {
    let d = daemon().await;
    write_mock(&d.mocks, "codex", &codex_mock(&d));
    let (project, conversation) = d.project().await;
    let run = d
        .start(json!({"agentId": "codex", "projectId": project, "message": "run echo hi"}))
        .await;
    let events = d.events(&run.run_id, None).await;
    assert_eq!(end_of(&events)["status"], "succeeded");
    let agent = agent_payloads(&events);
    let use_idx = agent
        .iter()
        .position(|p| p["type"] == "tool_use" && p["name"] == "Bash")
        .unwrap();
    assert_eq!(agent[use_idx]["id"], "item_3");
    assert_eq!(agent[use_idx]["input"]["command"], "/bin/zsh -lc 'echo hi'");
    let result_idx = agent
        .iter()
        .position(|p| p["type"] == "tool_result" && p["toolUseId"] == "item_3")
        .unwrap();
    assert!(use_idx < result_idx);
    assert_eq!(agent[result_idx]["content"], "hi\n");
    assert_eq!(agent[result_idx]["isError"], false);
    // Prompt went in on stdin (then EOF).
    let prompt = std::fs::read_to_string(d.mocks.join("codex-prompt.txt")).unwrap();
    assert!(prompt.ends_with("# User request\n\nrun echo hi"));
    // The captured thread id resumes the next turn: `exec resume … <id>`.
    d.settled_messages(&project, &conversation).await;
    let next = d
        .start(
            json!({"agentId": "codex", "projectId": project, "conversationId": conversation,
                      "message": "again"}),
        )
        .await;
    assert!(next.resumed);
    d.events(&next.run_id, None).await;
    let argv = argv_lines(&d);
    assert!(argv[0].starts_with("exec --json --skip-git-repo-check --sandbox workspace-write"));
    assert!(argv[1].starts_with("exec resume --json"));
    assert!(argv[1].ends_with("01a04341-7b7e-7750-aeb4-721b12024ac2"));
    // Codex has no steering channel, even while it runs.
    let live = d
        .start(
            json!({"agentId": "codex", "projectId": project, "conversationId": conversation,
                      "message": "linger"}),
        )
        .await;
    let res = d
        .post(
            &format!("/api/runs/{}/steer", live.run_id),
            &json!({"message": "x"}),
        )
        .await;
    assert_eq!(res.status().as_u16(), 409);
    let body: Value = res.json().await.unwrap();
    assert_eq!(body["error"]["code"], "RUNTIME_UNSUPPORTED");
    d.events(&live.run_id, None).await;
}

#[cfg(unix)] // the mock agent is a `sh` script
#[tokio::test]
async fn reused_client_request_id_returns_the_same_run() {
    let d = daemon().await;
    write_mock(&d.mocks, "claude", &claude_hello(&d.mocks));
    let (project, _) = d.project().await;
    let body = json!({"agentId": "claude", "projectId": project, "message": "hi",
                      "clientRequestId": "req-42"});
    let first = d.start(body.clone()).await;
    assert!(!first.reused);
    let again = d.start(body).await;
    assert!(again.reused);
    assert_eq!(again.run_id, first.run_id);
    assert_eq!(again.assistant_message_id, first.assistant_message_id);
    // Same key, different request: conflict.
    let res = d
        .post(
            "/api/runs",
            &json!({"agentId": "claude", "projectId": project, "message": "other",
                    "clientRequestId": "req-42"}),
        )
        .await;
    assert_eq!(res.status().as_u16(), 409);
    let err: Value = res.json().await.unwrap();
    assert_eq!(err["error"]["code"], "IDEMPOTENCY_CONFLICT");
    d.events(&first.run_id, None).await;
    // Exactly one agent process ran.
    assert_eq!(argv_lines(&d).len(), 1);
}

/// A prepared turn (Save as skill) keeps its short name as the user's
/// message and run title; the agent still gets the whole request.
#[cfg(unix)] // the mock agent is a `sh` script
#[tokio::test]
async fn a_shown_message_is_what_the_chat_keeps_and_the_agent_gets_the_request() {
    let d = daemon().await;
    write_mock(&d.mocks, "claude", &claude_hello(&d.mocks));
    let (project, conversation) = d.project().await;
    let run = d
        .start(json!({"agentId": "claude", "projectId": project, "conversationId": conversation,
                      "message": "# Prepared\n\nRun curl $OD_DAEMON_URL/x", "shownMessage": "Save as skill"}))
        .await;
    d.events(&run.run_id, None).await;
    let prompt = std::fs::read_to_string(d.mocks.join("prompts.log")).unwrap();
    assert!(prompt.contains("Run curl $OD_DAEMON_URL/x"), "{prompt}");
    let body = d
        .get_json(&format!(
            "/api/projects/{project}/conversations/{conversation}/messages"
        ))
        .await;
    let user = body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["role"] == "user")
        .cloned()
        .unwrap();
    assert_eq!(user["content"], "Save as skill");
    // Kept for a Retry after a reload, which must send the request again.
    assert_eq!(
        user["preparedMessage"],
        "# Prepared\n\nRun curl $OD_DAEMON_URL/x"
    );
    let info = d.get_json(&format!("/api/runs/{}", run.run_id)).await;
    assert!(!info.to_string().contains("OD_DAEMON_URL"), "{info}");
    assert!(
        info.to_string().contains("\"prompt\":\"Save as skill\""),
        "{info}"
    );
}

#[cfg(unix)] // the mock agent is a `sh` script
#[tokio::test]
async fn recorded_claude_stream_reaches_sse_as_the_golden_events() {
    let d = daemon().await;
    let rec = fixture("claude-cli-recordings/claude-2.1.259-partial-two-turns.jsonl");
    write_mock(
        &d.mocks,
        "claude",
        &format!(
            "{PROBES}\nIFS= read -r line\ncat \"{}\"\ncat >/dev/null\n",
            rec.display()
        ),
    );
    let (project, conversation) = d.project().await;
    let run = d
        .start(json!({"agentId": "claude", "projectId": project, "message": "go"}))
        .await;
    let events = d.events(&run.run_id, None).await;
    assert_eq!(events[0].event, "start");
    assert_eq!(events[0].data["protocolVersion"], 1);
    let expected: Vec<Value> = parse_all(
        &mut ClaudeParser::default(),
        &std::fs::read_to_string(rec).unwrap(),
    )
    .into_iter()
    .filter(|e| !matches!(e, AgentEvent::Error { .. }))
    .map(|e| serde_json::to_value(e).unwrap())
    .collect();
    assert_eq!(agent_payloads(&events), expected);
    let end = end_of(&events);
    assert_eq!(end["status"], "succeeded");
    assert!(
        end["artifactPaths"][0]
            .as_str()
            .unwrap()
            .ends_with("alpha.html")
    );
    // The stored message keeps the events minus the live-only input deltas
    // and in-flight rows.
    let messages = d.settled_messages(&project, &conversation).await;
    let stored = messages[1]["events"].as_array().unwrap();
    assert!(stored.iter().any(|e| e["type"] == "tool_use"));
    assert!(
        stored
            .iter()
            .all(|e| e["type"] != "tool_input_delta" && e["type"] != "tool_in_flight")
    );
    for live in ["tool_input_delta", "tool_in_flight"] {
        assert!(
            agent_payloads(&events).iter().any(|e| e["type"] == live),
            "{live}"
        );
    }
    assert_eq!(
        messages[1]["content"],
        "DONE1<artifact type=\"text/html\" title=\"Beta\">\n<!doctype html><html><body><h1>Beta</h1></body></html>\n</artifact>"
    );
}

#[cfg(unix)] // the mock agent is a `sh` script
#[tokio::test]
async fn transient_failure_without_output_is_retried_once() {
    let d = daemon().await;
    let count = d.mocks.join("count");
    write_mock(
        &d.mocks,
        "claude",
        &format!(
            r#"{PROBES}
n=$(cat "{c}" 2>/dev/null || echo 0); n=$((n+1)); echo $n > "{c}"
if [ $n -eq 1 ]; then echo "API Error: 429 Too Many Requests" >&2; exit 1; fi
IFS= read -r line
printf '{{"type":"assistant","message":{{"id":"m","content":[{{"type":"text","text":"ok"}}]}}}}\n'
printf '{{"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn"}}\n'
cat >/dev/null
"#,
            c = count.display()
        ),
    );
    let (project, _) = d.project().await;
    let run = d
        .start(json!({"agentId": "claude", "projectId": project, "message": "go"}))
        .await;
    let events = d.events(&run.run_id, None).await;
    let retry = events
        .iter()
        .find(|e| e.event == "run_retry_attempted")
        .unwrap();
    assert_eq!(retry.data["retry_attempt_index"], 1);
    assert_eq!(retry.data["failure_category"], "rate_limit");
    assert!(
        events.iter().all(|e| e.event != "error"),
        "retried error must stay hidden"
    );
    assert_eq!(end_of(&events)["status"], "succeeded");
    assert_eq!(std::fs::read_to_string(count).unwrap().trim(), "2");
}

#[cfg(unix)] // the mock agent is a `sh` script
#[tokio::test]
async fn failed_resume_silently_reseeds_a_fresh_session() {
    let d = daemon().await;
    let log = d.mocks.display().to_string();
    write_mock(
        &d.mocks,
        "claude",
        &format!(
            r#"{PROBES}
echo "$*" >> "{log}/argv.log"
{PARSE_SESSION}
case "$*" in *--resume*)
  echo "No conversation found with session ID: $sid" >&2; exit 1;;
esac
IFS= read -r line
printf '%s\n' "$line" >> "{log}/prompts.log"
printf '{{"type":"system","subtype":"init","session_id":"%s","model":"mock"}}\n' "$sid"
printf '{{"type":"assistant","message":{{"id":"m-%s","content":[{{"type":"text","text":"hello"}}]}}}}\n' "$$"
printf '{{"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn"}}\n'
cat >/dev/null
"#
        ),
    );
    let (project, conversation) = d.project().await;
    let body = |m: &str| json!({"agentId": "claude", "projectId": project, "conversationId": conversation, "message": m});
    let first = d.start(body("one")).await;
    d.events(&first.run_id, None).await;
    d.settled_messages(&project, &conversation).await;
    let second = d.start(body("two")).await;
    assert!(second.resumed);
    let events = d.events(&second.run_id, None).await;
    assert_eq!(end_of(&events)["status"], "succeeded");
    assert!(events.iter().all(|e| e.event != "error"));
    let argv = argv_lines(&d);
    assert_eq!(argv.len(), 3);
    assert!(flag_value(&argv[1], "--resume").is_some());
    assert!(flag_value(&argv[2], "--session-id").is_some());
    // The fresh session got the full transcript.
    let prompts = std::fs::read_to_string(d.mocks.join("prompts.log")).unwrap();
    let last: Value = serde_json::from_str(prompts.lines().last().unwrap()).unwrap();
    let text = last["message"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("## user\none") && text.ends_with("# User request\n\ntwo"));
    // And the stored session now points at it.
    d.settled_messages(&project, &conversation).await;
    let stored = d
        .state
        .store
        .get_agent_session(&conversation, "claude")
        .unwrap()
        .unwrap();
    assert_eq!(
        Some(stored.session_id),
        flag_value(&argv[2], "--session-id")
    );
}

#[cfg(unix)] // the mock agent is a `sh` script
#[tokio::test]
async fn silent_agent_times_out() {
    let d = daemon_with(Options {
        idle_timeout: Some(Duration::from_millis(300)),
        kill_grace: Duration::from_millis(500),
        ..Options::default()
    })
    .await;
    write_mock(
        &d.mocks,
        "claude",
        &format!("{PROBES}\nIFS= read -r line\nsleep 30\n"),
    );
    let (project, _) = d.project().await;
    let run = d
        .start(json!({"agentId": "claude", "projectId": project, "message": "go"}))
        .await;
    let events = d.events(&run.run_id, None).await;
    let end = end_of(&events);
    assert_eq!(end["status"], "failed");
    assert_eq!(end["failureCategory"], "timeout");
    assert!(events.iter().any(|e| e.event == "error"));
    // A timeout is not transient: no retry.
    assert!(events.iter().all(|e| e.event != "run_retry_attempted"));
}

#[cfg(unix)] // the mock agent is a `sh` script
#[tokio::test]
async fn agent_env_permission_mode_and_skill_staging() {
    let content = tempfile::tempdir().unwrap();
    let skill = content.path().join("skills/mock-deck");
    std::fs::create_dir_all(skill.join("assets")).unwrap();
    std::fs::write(
        skill.join("SKILL.md"),
        "---\nname: mock-deck\ndescription: A test skill.\n---\n\nRead assets/template.html first.\n",
    )
    .unwrap();
    std::fs::write(skill.join("assets/template.html"), "<html></html>").unwrap();
    let d = daemon_with(Options {
        content_root: Some(content.path().to_path_buf()),
        extra_env: vec![("OD_API_TOKEN".into(), "do-not-leak".into())],
        ..Options::default()
    })
    .await;
    std::fs::write(
        d.data.join("app-config.json"),
        r#"{"agent_permission_mode": "ask"}"#,
    )
    .unwrap();
    write_mock(
        &d.mocks,
        "claude",
        &format!(
            r#"{PROBES}
echo "$*" >> "{log}/argv.log"
env | grep -E '^(OD_|CLAUDE_CODE)' | sort > "{log}/env.txt"
IFS= read -r line
printf '%s\n' "$line" >> "{log}/prompts.log"
printf '{{"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn"}}\n'
cat >/dev/null
"#,
            log = d.mocks.display()
        ),
    );
    let (project, _) = d.project().await;
    let run = d
        .start(
            json!({"agentId": "claude", "projectId": project, "message": "go",
                      "skillId": "mock-deck"}),
        )
        .await;
    assert_eq!(
        end_of(&d.events(&run.run_id, None).await)["status"],
        "succeeded"
    );
    let argv = argv_lines(&d);
    assert_eq!(
        flag_value(&argv[0], "--permission-mode").as_deref(),
        Some("acceptEdits")
    );
    let env = std::fs::read_to_string(d.mocks.join("env.txt")).unwrap();
    assert!(!env.contains("OD_API_TOKEN"), "{env}");
    for key in [
        "OD_DATA_DIR=",
        "OD_DAEMON_URL=http://127.0.0.1:",
        "OD_TOOL_TOKEN=odt_",
        "OD_PROJECT_DIR=",
        "OD_BIN=",
        "OD_NODE_BIN=",
        "CLAUDE_CODE_ENABLE_TODO_TOOLS=1",
        "CLAUDE_CODE_DISABLE_BACKGROUND_TASKS=1",
    ] {
        assert!(env.contains(key), "missing {key} in {env}");
    }
    assert!(env.contains(&format!("OD_PROJECT_ID={project}")));
    // Staged as a real copy under the project, named like the preamble.
    let staged = d.data.join("projects").join(&project).join(".od-skills");
    let entry = std::fs::read_dir(&staged).unwrap().next().unwrap().unwrap();
    assert!(
        entry
            .file_name()
            .to_string_lossy()
            .starts_with("mock-deck-")
    );
    assert!(!entry.path().is_symlink());
    assert!(entry.path().join("assets/template.html").is_file());
    let prompt = std::fs::read_to_string(d.mocks.join("prompts.log")).unwrap();
    assert!(prompt.contains("## Active skill — mock-deck"));
    assert!(prompt.contains(".od-skills/mock-deck-"));
    // The run's tool token was revoked when it ended.
    let token = env
        .lines()
        .find_map(|l| l.strip_prefix("OD_TOOL_TOKEN="))
        .unwrap()
        .to_owned();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        d.state
            .runs
            .tokens
            .authorize(&token, "/api/tools/x")
            .is_none()
    );
}

#[cfg(unix)] // the mock agent is a `sh` script
#[tokio::test]
async fn agents_endpoint_detects_mocks_and_missing_binaries() {
    let d = daemon().await;
    // Nothing installed yet: no agent found for setup.
    let none = d.get_json("/api/agents").await;
    assert!(
        none["agents"]
            .as_array()
            .unwrap()
            .iter()
            .all(|a| a["available"] == false),
        "{none}"
    );
    let steps = d.get_json("/api/usage").await["setup"]["steps"].clone();
    assert_eq!(steps.as_array().unwrap().len(), 1, "{steps}");
    write_mock(&d.mocks, "claude", &claude_hello(&d.mocks));
    let body = d.get_json("/api/agents").await;
    let agents = body["agents"].as_array().unwrap();
    let claude = agents.iter().find(|a| a["id"] == "claude").unwrap();
    assert_eq!(claude["available"], true);
    assert_eq!(claude["version"], "mock 1.0");
    assert_eq!(
        claude["capabilities"],
        json!(["--include-partial-messages"])
    );
    assert_eq!(claude["supportsSteer"], true);
    let codex = agents.iter().find(|a| a["id"] == "codex").unwrap();
    assert_eq!(codex["supportsSteer"], false);
    // Finding an agent is setup step 2 (Settings ▸ About ▸ Your usage).
    let steps = d.get_json("/api/usage").await["setup"]["steps"].clone();
    assert_eq!(steps[1]["step"], "agent_found", "{steps}");
}

/// Puts `version` in the mock `claude` with the size and time the binary
/// had: no key of the daemon's cache can see the change.
#[cfg(unix)]
fn same_stamp_claude(dir: &std::path::Path, version: &str) {
    let bin = dir.join("claude");
    let was = std::fs::metadata(&bin).unwrap().modified().unwrap();
    std::fs::write(&bin, format!("#!/bin/sh\necho '{version}'\n")).unwrap();
    std::fs::File::options()
        .write(true)
        .open(&bin)
        .unwrap()
        .set_modified(was)
        .unwrap();
}

fn claude_version(body: &Value) -> Value {
    body["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["id"] == "claude")
        .unwrap()["version"]
        .clone()
}

/// `GET /api/agents` answers from the daemon's memory while the binary is
/// as it was, then detects again in the background for the next request.
#[cfg(unix)] // the mock agent is a `sh` script
#[tokio::test]
async fn agents_answer_from_memory_then_detect_again_behind() {
    let d = daemon().await;
    write_mock(&d.mocks, "claude", "echo 'mock 1.0'\n");
    assert_eq!(claude_version(&d.get_json("/api/agents").await), "mock 1.0");
    same_stamp_claude(&d.mocks, "mock 1.1");
    assert_eq!(
        claude_version(&d.get_json("/api/agents").await),
        "mock 1.0",
        "answered from memory"
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        if claude_version(&d.get_json("/api/agents").await) == "mock 1.1" {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "never detected again");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Check again and the setup dialog's Detect probe at once, and what they
/// find is what `GET /api/agents` answers next.
#[cfg(unix)]
#[tokio::test]
async fn rescan_and_detect_probe_now_and_keep_what_they_find() {
    let d = daemon().await;
    write_mock(&d.mocks, "claude", "echo 'mock 1.0'\n");
    assert_eq!(claude_version(&d.get_json("/api/agents").await), "mock 1.0");
    same_stamp_claude(&d.mocks, "mock 1.1");
    let res = d.post("/api/agents/claude/detect", &json!({})).await;
    let body: Value = res.json().await.unwrap();
    assert_eq!(body["agent"]["version"], "mock 1.1", "{body}");
    assert_eq!(claude_version(&d.get_json("/api/agents").await), "mock 1.1");
    same_stamp_claude(&d.mocks, "mock 1.2");
    let res = d.post("/api/agents/rescan", &json!({})).await;
    assert_eq!(claude_version(&res.json().await.unwrap()), "mock 1.2");
    assert_eq!(claude_version(&d.get_json("/api/agents").await), "mock 1.2");
}

/// A saved API key makes BYOK available in the list, but it is not an
/// agent found for setup: that step is for an installed CLI.
#[tokio::test]
async fn a_saved_api_key_alone_is_not_an_agent_found() {
    let d = daemon().await;
    let res = d
        .http
        .put(format!("{}/api/app-config", d.base))
        .json(&json!({ "byok": {"protocol": "anthropic", "apiKey": "sk-ant-e2e-1234"} }))
        .send()
        .await
        .unwrap();
    assert!(res.status().is_success(), "{}", res.text().await.unwrap());
    let body = d.get_json("/api/agents").await;
    let available = body["agents"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|a| a["available"] == true)
        .map(|a| a["id"].clone())
        .collect::<Vec<_>>();
    assert_eq!(available, [json!("byok")], "{body}");
    let steps = d.get_json("/api/usage").await["setup"]["steps"].clone();
    assert!(
        steps
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m["step"] != "agent_found"),
        "{steps}"
    );
}

/// Onboarding ▸ Check again in the app: an agent installed after start in a
/// folder only the login shell's new `PATH` names (a new nvm Node) is not
/// found by a plain detection, and is found once rescan asks the shell.
#[cfg(unix)]
#[tokio::test]
async fn rescan_asks_the_login_shell_and_finds_a_new_agent() {
    let shell_dir = tempfile::tempdir().unwrap();
    let late = shell_dir.path().join("nvm-v24-bin");
    std::fs::create_dir_all(&late).unwrap();
    let shell = shell_dir.path().join("fake-shell");
    std::fs::write(
        &shell,
        format!(
            "#!/bin/sh\nPATH={}:/usr/bin\nexport PATH\nshift\neval \"$1\"\n",
            late.display()
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755)).unwrap();
    // A new binary's first exec can take seconds on a loaded Mac (it scans
    // it); run it once so the rescan's 3 s login shell limit is not that.
    std::process::Command::new(&shell)
        .args(["-ilc", "true"])
        .status()
        .unwrap();
    let d = daemon_with(Options {
        login_shell: Some(shell),
        ..Options::default()
    })
    .await;
    let claude = |v: &Value| {
        v["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["id"] == "claude")
            .cloned()
            .unwrap()
    };
    write_mock(&late, "claude", &claude_hello(&d.mocks));
    let before = d.get_json("/api/agents").await;
    assert_eq!(
        claude(&before)["available"],
        false,
        "found without a rescan"
    );
    let res = d.post("/api/agents/rescan", &json!({})).await;
    assert_eq!(res.status(), 200);
    let after: Value = res.json().await.unwrap();
    assert_eq!(claude(&after)["available"], true, "{after}");
    assert!(
        claude(&after)["path"]
            .as_str()
            .unwrap()
            .starts_with(late.to_str().unwrap())
    );
}

#[tokio::test]
async fn unknown_agent_and_run_are_rejected() {
    let d = daemon().await;
    let (project, _) = d.project().await;
    let res = d
        .post(
            "/api/runs",
            &json!({"agentId": "nope", "projectId": project, "message": "x"}),
        )
        .await;
    assert_eq!(res.status().as_u16(), 400);
    let res = d
        .http
        .get(format!("{}/api/runs/missing/events", d.base))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 404);
    let res = d.post("/api/runs/missing/cancel", &json!({})).await;
    assert_eq!(res.status().as_u16(), 404);
}

#[cfg(unix)] // the mock agent is a `sh` script
#[tokio::test]
async fn conversation_that_moved_on_is_not_resumed() {
    let d = daemon().await;
    write_mock(&d.mocks, "claude", &claude_hello(&d.mocks));
    let (project, conversation) = d.project().await;
    let body = |m: &str| json!({"agentId": "claude", "projectId": project, "conversationId": conversation, "message": m});
    let first = d.start(body("one")).await;
    d.events(&first.run_id, None).await;
    d.settled_messages(&project, &conversation).await;
    // Another reply lands after the session's last message.
    let res = d
        .http
        .put(format!(
            "{}/api/projects/{project}/conversations/{conversation}/messages/other-1",
            d.base
        ))
        .json(&json!({"role": "assistant", "content": "from another agent"}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 200);
    let second = d.start(body("two")).await;
    assert!(!second.resumed);
    d.events(&second.run_id, None).await;
    let argv = argv_lines(&d);
    assert!(flag_value(&argv[1], "--resume").is_none());
}

#[cfg(unix)] // the mock agent is a `sh` script
#[tokio::test]
async fn retry_happens_at_most_once() {
    let d = daemon().await;
    let count = d.mocks.join("count");
    write_mock(
        &d.mocks,
        "claude",
        &format!(
            r#"{PROBES}
n=$(cat "{c}" 2>/dev/null || echo 0); n=$((n+1)); echo $n > "{c}"
echo "read ECONNRESET" >&2; exit 1
"#,
            c = count.display()
        ),
    );
    let (project, _) = d.project().await;
    let run = d
        .start(json!({"agentId": "claude", "projectId": project, "message": "go"}))
        .await;
    let events = d.events(&run.run_id, None).await;
    let retries = events
        .iter()
        .filter(|e| e.event == "run_retry_attempted")
        .count();
    assert_eq!(retries, 1);
    let end = end_of(&events);
    assert_eq!(end["status"], "failed");
    assert_eq!(end["failureCategory"], "transient");
    assert_eq!(std::fs::read_to_string(count).unwrap().trim(), "2");
}

#[cfg(unix)] // the mock agent is a `sh` script
#[tokio::test]
async fn failure_after_visible_output_is_not_retried() {
    let d = daemon().await;
    let count = d.mocks.join("count");
    write_mock(
        &d.mocks,
        "claude",
        &format!(
            r#"{PROBES}
n=$(cat "{c}" 2>/dev/null || echo 0); n=$((n+1)); echo $n > "{c}"
IFS= read -r line
printf '{{"type":"assistant","message":{{"id":"m","content":[{{"type":"text","text":"partial"}}]}}}}\n'
echo "read ECONNRESET" >&2; exit 1
"#,
            c = count.display()
        ),
    );
    let (project, _) = d.project().await;
    let run = d
        .start(json!({"agentId": "claude", "projectId": project, "message": "go"}))
        .await;
    let events = d.events(&run.run_id, None).await;
    assert!(events.iter().all(|e| e.event != "run_retry_attempted"));
    assert_eq!(end_of(&events)["status"], "failed");
    assert_eq!(std::fs::read_to_string(count).unwrap().trim(), "1");
}

/// Decision 1: `auto` by default; Settings › "Ask first" (`PUT
/// /api/app-config`) switches Claude to `acceptEdits` and drops Codex's
/// self-approval flag on the next run.
#[cfg(unix)] // the mock agent is a `sh` script
#[tokio::test]
async fn settings_permission_mode_reaches_the_agent_argv() {
    let d = daemon().await;
    write_mock(&d.mocks, "claude", &claude_hello(&d.mocks));
    write_mock(&d.mocks, "codex", &codex_mock(&d));
    let (project, _) = d.project().await;
    async fn run(d: &Daemon, project: &str, agent: &str) {
        let body = json!({"agentId": agent, "projectId": project, "message": "go"});
        let run = d.start(body).await;
        let end = end_of(&d.events(&run.run_id, None).await).clone();
        assert_eq!(end["status"], "succeeded", "{agent}: {end}");
    }
    let network = "sandbox_workspace_write.network_access=true";

    run(&d, &project, "claude").await;
    run(&d, &project, "codex").await;
    let res = d
        .http
        .put(format!("{}/api/app-config", d.base))
        .json(&json!({"agentPermissionMode": "ask"}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 200);
    run(&d, &project, "claude").await;
    run(&d, &project, "codex").await;

    let argv = argv_lines(&d);
    assert_eq!(argv.len(), 4, "{argv:?}");
    assert_eq!(
        flag_value(&argv[0], "--permission-mode").as_deref(),
        Some("bypassPermissions")
    );
    assert!(argv[1].contains(network), "{}", argv[1]);
    assert_eq!(
        flag_value(&argv[2], "--permission-mode").as_deref(),
        Some("acceptEdits")
    );
    assert!(!argv[3].contains(network), "{}", argv[3]);
}

/// Mocks `claude` like a Node CLI: ignores the closed pipe and keeps
/// working, then writes the returned file 3 s after it started.
#[cfg(unix)]
fn late_writer(d: &Daemon) -> std::path::PathBuf {
    let late = d.mocks.join("late.html");
    write_mock(
        &d.mocks,
        "claude",
        &format!(
            r#"{PROBES}
trap '' PIPE
IFS= read -r line
printf '{{"type":"system","subtype":"init","session_id":"s","model":"mock"}}\n'
i=0
while [ $i -lt 15 ]; do sleep 0.2; printf '{{"type":"assistant","message":{{"id":"m%s","content":[{{"type":"text","text":"."}}]}}}}\n' "$i" 2>/dev/null; i=$((i + 1)); done
printf 'late' > "{late}"
"#,
            late = late.display()
        ),
    );
    late
}

#[cfg(unix)] // the mock agent is a `sh` script
#[tokio::test]
async fn shutdown_stops_running_agents_like_stop() {
    // QA-026: quitting must not leave the agent editing the project.
    let d = daemon_with(Options {
        kill_grace: Duration::from_millis(500),
        ..Options::default()
    })
    .await;
    let late = late_writer(&d);
    let (project, conversation) = d.project().await;
    let run = d
        .start(json!({"agentId": "claude", "projectId": project,
                      "conversationId": conversation, "message": "go"}))
        .await;
    let started = Instant::now();
    let mut reader = d.stream(&run.run_id, None).await;
    while let Some(ev) = reader.next().await {
        if ev.event == "agent" && ev.data["type"] == "status" {
            break;
        }
    }
    // What quitting the desktop app asks about (QA-114).
    assert_eq!(d.state.runs.running(), 1);

    let stopped = tokio::time::timeout(Duration::from_secs(10), d.state.shutdown())
        .await
        .expect("shutdown did not return");
    assert_eq!(stopped, od_server::Stopped::All);
    assert_eq!(d.state.runs.running(), 0);
    // Nobody pressed Stop: the run ends stopped by Contour quitting
    // (QA-114), not as a lost connection or a crash (UI-008).
    let reg = d.state.runs.registry.get(&run.run_id).unwrap();
    assert_eq!(reg.status(), od_contracts::RunStatus::Canceled);
    let events = d.events(&run.run_id, None).await;
    let end = events.last().unwrap();
    assert_eq!(end.event, "end");
    assert_eq!(end.data["failureCategory"], "app_quit", "{:?}", end.data);
    // The turn is recorded as ended before shutdown returns.
    let body = d
        .get_json(&format!(
            "/api/projects/{project}/conversations/{conversation}/messages"
        ))
        .await;
    let assistant = body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["role"] == "assistant")
        .cloned()
        .unwrap();
    assert_eq!(assistant["runStatus"], "canceled");
    // The cause goes with the turn: opened again, it says Contour was quit.
    let codes: Vec<&Value> = assistant["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["type"] == "error")
        .map(|e| &e["code"])
        .collect();
    assert_eq!(codes, [&json!(od_contracts::APP_QUIT_CODE)], "{assistant}");
    if let Some(left) = Duration::from_secs(4).checked_sub(started.elapsed()) {
        tokio::time::sleep(left).await;
    }
    assert!(!late.exists(), "the agent kept working after shutdown");
}

#[cfg(unix)] // the mock agent is a `sh` script
#[tokio::test]
async fn quitting_keeps_the_files_the_agent_wrote_listed() {
    // QA-114: the change had landed; the stopped turn still lists it.
    let d = daemon_with(Options {
        kill_grace: Duration::from_millis(500),
        ..Options::default()
    })
    .await;
    write_mock(
        &d.mocks,
        "claude",
        &format!(
            r#"{PROBES}
IFS= read -r line
printf '{{"type":"system","subtype":"init","session_id":"s","model":"mock"}}\n'
printf 'new headline' > early.html
printf '{{"type":"assistant","message":{{"id":"m1","content":[{{"type":"tool_use","id":"t1","name":"Write","input":{{"file_path":"early.html","content":"new headline"}}}}]}}}}\n'
printf 'by the shell' > shell.html
printf '{{"type":"assistant","message":{{"id":"m2","content":[{{"type":"text","text":"wrote it"}}]}}}}\n'
i=0
while [ $i -lt 100 ]; do sleep 0.1; i=$((i + 1)); done
"#
        ),
    );
    let (project, conversation) = d.project().await;
    let run = d
        .start(json!({"agentId": "claude", "projectId": project,
                      "conversationId": conversation, "message": "go"}))
        .await;
    let mut reader = d.stream(&run.run_id, None).await;
    while let Some(ev) = reader.next().await {
        if ev.event == "agent" && ev.data["type"] == "text_delta" {
            break;
        }
    }
    let stopped = tokio::time::timeout(Duration::from_secs(10), d.state.shutdown())
        .await
        .expect("shutdown did not return");
    assert_eq!(stopped, od_server::Stopped::All);
    let events = d.events(&run.run_id, None).await;
    let end = end_of(&events);
    assert_eq!(
        (end["status"].clone(), end["failureCategory"].clone()),
        (json!("canceled"), json!("app_quit")),
        "{end}"
    );
    let paths: Vec<&str> = end["artifactPaths"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    // `artifactPaths` holds the files written outside the write tools.
    assert!(
        paths.iter().any(|p| p.ends_with("/shell.html")),
        "the file the shell wrote before the quit: {paths:?}"
    );
    // What the chat lists the turn's files from once opened again: the
    // stored `tool_use` rows (the agent's Write, and the row the turn
    // added for the shell's file), kept before the quit's mark.
    let messages = d.settled_messages(&project, &conversation).await;
    let stored = messages[1]["events"].as_array().unwrap();
    let written = |name: &str| {
        stored
            .iter()
            .position(|e| {
                e["type"] == "tool_use"
                    && e["input"]["file_path"]
                        .as_str()
                        .is_some_and(|f| f.ends_with(name))
            })
            .unwrap_or_else(|| panic!("{name} is listed: {stored:?}"))
    };
    let quit = stored
        .iter()
        .position(|e| e["type"] == "error" && e["code"] == od_contracts::APP_QUIT_CODE)
        .unwrap_or_else(|| panic!("the quit's mark: {stored:?}"));
    assert!(written("early.html") < quit, "{stored:?}");
    assert!(written("shell.html") < quit, "{stored:?}");
    assert_eq!(
        quit,
        stored.len() - 1,
        "the mark closes the events: {stored:?}"
    );
    drop(reader);
}

#[cfg(unix)] // the mock agent is a `sh` script
#[tokio::test]
async fn a_file_uploaded_during_a_run_is_not_listed_as_the_runs() {
    // UI-012: the user's upload, not the agent's write.
    let d = daemon().await;
    write_mock(
        &d.mocks,
        "claude",
        &format!(
            r#"{PROBES}
IFS= read -r line
printf '{{"type":"system","subtype":"init","session_id":"s","model":"mock"}}\n'
sleep 1.5
printf 'mine' > mine.html
printf '{{"type":"result","subtype":"success","is_error":false,"result":"ok","session_id":"s"}}\n'
"#
        ),
    );
    let (project, conversation) = d.project().await;
    let run = d
        .start(json!({"agentId": "claude", "projectId": project,
                      "conversationId": conversation, "message": "go"}))
        .await;
    let mut reader = d.stream(&run.run_id, None).await;
    while let Some(ev) = reader.next().await {
        if ev.event == "agent" && ev.data["type"] == "status" {
            break;
        }
    }
    let boundary = "XyZ";
    let body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"files\"; filename=\"sample.txt\"\r\nContent-Type: text/plain\r\n\r\nhello\r\n--{boundary}--\r\n"
    );
    let res = d
        .http
        .post(format!("{}/api/projects/{project}/upload", d.base))
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(body)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 200);
    let up: Value = res.json().await.unwrap();
    let uploaded = up["files"][0]["path"].as_str().unwrap().to_owned();

    let events = d.events(&run.run_id, None).await;
    let end = end_of(&events);
    assert_eq!(end["status"], "succeeded", "{end}");
    let paths: Vec<&str> = end["artifactPaths"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(
        paths.iter().any(|p| p.ends_with("/mine.html")),
        "the agent's file: {paths:?}"
    );
    assert!(
        !paths.iter().any(|p| p.ends_with(&format!("/{uploaded}"))),
        "the upload {uploaded} is not the run's: {paths:?}"
    );
}

#[cfg(unix)] // the mock agent is a `sh` script
#[tokio::test]
async fn a_file_the_app_creates_during_a_run_is_not_listed_as_the_runs() {
    // UI-012 for `POST /files` (New file, a sketch, a preview capture): a
    // file the browser makes is the user's; `od files write` (no `Origin`),
    // as an agent calls it, and a file the agent made before the user
    // saved it, stay the turn's.
    let d = daemon().await;
    write_mock(
        &d.mocks,
        "claude",
        &format!(
            r#"{PROBES}
IFS= read -r line
printf '{{"type":"system","subtype":"init","session_id":"s","model":"mock"}}\n'
printf '<p>agent</p>' > page.html
sleep 1.5
printf '{{"type":"result","subtype":"success","is_error":false,"result":"ok","session_id":"s"}}\n'
"#
        ),
    );
    let (project, conversation) = d.project().await;
    // A page from before the run, which the agent leaves alone.
    let before = d
        .http
        .post(format!("{}/api/projects/{project}/files", d.base))
        .json(&json!({"name": "old.html", "content": "<p>old</p>"}))
        .send()
        .await
        .unwrap();
    assert_eq!(before.status().as_u16(), 200);
    let run = d
        .start(json!({"agentId": "claude", "projectId": project,
                      "conversationId": conversation, "message": "go"}))
        .await;
    let mut reader = d.stream(&run.run_id, None).await;
    while let Some(ev) = reader.next().await {
        if ev.event == "agent" && ev.data["type"] == "status" {
            break;
        }
    }
    let write = |name: &str, origin: bool| {
        let mut req = d
            .http
            .post(format!("{}/api/projects/{project}/files", d.base))
            .json(&json!({"name": name, "content": "# notes"}));
        if origin {
            req = req.header("origin", d.base.clone());
        }
        req.send()
    };
    // The agent's page is there before the user saves over it.
    let raw = format!("{}/api/projects/{project}/raw/page.html", d.base);
    for _ in 0..200 {
        if d.http.get(&raw).send().await.unwrap().status().is_success() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        write("page.html", true).await.unwrap().status().as_u16(),
        200
    );
    assert_eq!(
        write("notes.md", true).await.unwrap().status().as_u16(),
        200
    );
    assert_eq!(write("cli.md", false).await.unwrap().status().as_u16(), 200);
    assert_eq!(
        write("old.html", true).await.unwrap().status().as_u16(),
        200
    );

    let events = d.events(&run.run_id, None).await;
    let end = end_of(&events);
    assert_eq!(end["status"], "succeeded", "{end}");
    let paths: Vec<&str> = end["artifactPaths"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(
        paths.iter().any(|p| p.ends_with("/cli.md")),
        "an agent's `od files write` is the turn's: {paths:?}"
    );
    assert!(
        paths.iter().any(|p| p.ends_with("/page.html")),
        "the agent made page.html this turn; the user saving it later keeps it the turn's: {paths:?}"
    );
    assert!(
        !paths.iter().any(|p| p.ends_with("/notes.md")),
        "the app's file is not the run's: {paths:?}"
    );
    assert!(
        !paths.iter().any(|p| p.ends_with("/old.html")),
        "a page from before the run the user saved over is not the run's: {paths:?}"
    );
}

#[cfg(unix)] // the mock agent is a `sh` script
#[tokio::test]
async fn a_run_stopped_before_quitting_stays_stopped() {
    // The user pressed Stop and quit while the agent was still in its
    // grace period: the turn is theirs, "Stopped", not cut off.
    let d = daemon_with(Options {
        kill_grace: Duration::from_secs(2),
        ..Options::default()
    })
    .await;
    write_mock(
        &d.mocks,
        "claude",
        &format!(
            r#"{PROBES}
trap '' TERM PIPE
IFS= read -r line
printf '{{"type":"system","subtype":"init","session_id":"s","model":"mock"}}\n'
i=0
while [ $i -lt 100 ]; do sleep 0.1; i=$((i + 1)); done
"#
        ),
    );
    let (project, conversation) = d.project().await;
    let run = d
        .start(json!({"agentId": "claude", "projectId": project,
                      "conversationId": conversation, "message": "go"}))
        .await;
    let mut reader = d.stream(&run.run_id, None).await;
    while let Some(ev) = reader.next().await {
        if ev.event == "agent" && ev.data["type"] == "status" {
            break;
        }
    }
    let res = d
        .post(&format!("/api/runs/{}/cancel", run.run_id), &json!({}))
        .await;
    assert_eq!(res.status().as_u16(), 200);
    // The agent ignores SIGTERM: it is still running when Contour quits.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(d.state.runs.engine.in_flight(), 1);

    let stopped = tokio::time::timeout(Duration::from_secs(10), d.state.shutdown())
        .await
        .expect("shutdown did not return");
    assert_eq!(stopped, od_server::Stopped::All);
    let events = d.events(&run.run_id, None).await;
    let end = events.last().unwrap();
    assert_eq!(end.event, "end");
    assert_eq!(end.data["status"], "canceled", "{:?}", end.data);
    assert!(end.data["failureCategory"].is_null(), "{:?}", end.data);
}

#[cfg(unix)] // the mock agent is a `sh` script
#[tokio::test]
async fn stopping_the_server_stops_runs_whose_stream_is_open() {
    // QA-026 for `od daemon`: the UI keeps the run's event stream open, and
    // the server waits for open responses before it stops. The agent must
    // stop at the signal, not when it is done.
    let mut d = daemon_with(Options {
        kill_grace: Duration::from_millis(500),
        ..Options::default()
    })
    .await;
    let late = late_writer(&d);
    let (project, conversation) = d.project().await;
    let run = d
        .start(json!({"agentId": "claude", "projectId": project,
                      "conversationId": conversation, "message": "go"}))
        .await;
    let started = Instant::now();
    let mut reader = d.stream(&run.run_id, None).await;
    while let Some(ev) = reader.next().await {
        if ev.event == "agent" && ev.data["type"] == "status" {
            break;
        }
    }

    // The stream stays open, as in the browser.
    tokio::time::timeout(Duration::from_secs(10), d.stop_serving())
        .await
        .expect("the server did not stop")
        .unwrap();
    // Stopped by Contour quitting, not by Stop: canceled as app_quit
    // (QA-114), never "Lost the connection".
    let reg = d.state.runs.registry.get(&run.run_id).unwrap();
    assert_eq!(reg.status(), od_contracts::RunStatus::Canceled);
    assert_eq!(
        reg.end_payload().and_then(|e| e.failure_category),
        Some(od_contracts::FailureCategory::AppQuit)
    );
    if let Some(left) = Duration::from_secs(4).checked_sub(started.elapsed()) {
        tokio::time::sleep(left).await;
    }
    assert!(!late.exists(), "the agent kept working after the stop");
    drop(reader);
}

#[tokio::test]
async fn stopping_the_server_does_not_wait_for_project_streams() {
    // An open project shows its file events over a stream that only ends
    // when the client leaves: the stop must not wait for the browser.
    let mut d = daemon().await;
    let (project, _) = d.project().await;
    let res = d
        .http
        .get(format!("{}/api/projects/{project}/events", d.base))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 200);
    let started = Instant::now();
    tokio::time::timeout(Duration::from_secs(15), d.stop_serving())
        .await
        .expect("the server waited for the project stream")
        .unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "{:?}",
        started.elapsed()
    );
    drop(res);
}

/// PO 28/11 item 5: a Claude turn that writes files gets a folder of its
/// own for the pictures of its render (`OD_LOOK_DIR`, outside the
/// project, readable in Ask mode through `--add-dir`) and the prompt step
/// that uses it; the folder is gone when the turn ends. An agent that
/// cannot open an image, and Ask mode, get neither.
#[cfg(unix)] // the mock agent is a `sh` script
#[tokio::test]
async fn a_claude_turn_looks_into_a_folder_removed_when_it_ends() {
    let d = daemon().await;
    let log = d.mocks.display().to_string();
    write_mock(
        &d.mocks,
        "claude",
        &format!(
            r#"{PROBES}
echo "$*" >> "{log}/argv.log"
echo "${{OD_LOOK_DIR:-none}}" >> "{log}/look.log"
if [ -n "$OD_LOOK_DIR" ]; then printf x > "$OD_LOOK_DIR/look-1.png"; fi
IFS= read -r line
printf '%s\n' "$line" >> "{log}/prompts.log"
printf '{{"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn"}}\n'
cat >/dev/null
"#
        ),
    );
    let fixture = fixture("codex/turn-exec-json.jsonl");
    write_mock(
        &d.mocks,
        "codex",
        &format!(
            r#"{PROBES}
echo "${{OD_LOOK_DIR:-none}}" >> "{log}/look.log"
cat > "{log}/codex-prompt.txt"
cat "{fixture}"
"#,
            fixture = fixture.display()
        ),
    );
    let (project, _) = d.project().await;
    async fn run(d: &Daemon, body: Value) {
        let run = d.start(body).await;
        let end = end_of(&d.events(&run.run_id, None).await).clone();
        assert_eq!(end["status"], "succeeded", "{end}");
    }
    let rule = "## Look at your render before you finish";

    run(
        &d,
        json!({"agentId": "claude", "projectId": project, "message": "go"}),
    )
    .await;
    let looks: Vec<String> = std::fs::read_to_string(d.mocks.join("look.log"))
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    let dir = std::path::PathBuf::from(&looks[0]);
    assert!(dir.is_absolute(), "{looks:?}");
    let project_dir = d.data.join("projects").join(&project);
    assert!(!dir.starts_with(&project_dir), "outside the project");
    assert!(!dir.starts_with(&d.data), "outside the data folder");
    assert_eq!(
        flag_value(&argv_lines(&d)[0], "--add-dir").as_deref(),
        Some(looks[0].as_str()),
        "Ask mode may read it"
    );
    let prompt = std::fs::read_to_string(d.mocks.join("prompts.log")).unwrap();
    assert!(prompt.contains(rule));
    let deadline = Instant::now() + Duration::from_secs(5);
    while dir.exists() {
        assert!(
            Instant::now() < deadline,
            "{} left after the turn",
            dir.display()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        !std::fs::read_dir(&project_dir).unwrap().any(|e| e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("look-")),
        "the picture never lands in the project"
    );

    // Ask mode writes no file: no look, no folder.
    run(
        &d,
        json!({"agentId": "claude", "projectId": project, "message": "why?",
               "sessionMode": "chat"}),
    )
    .await;
    // An agent with no image reading, in a mode that writes: neither.
    run(
        &d,
        json!({"agentId": "codex", "projectId": project, "message": "go",
               "sessionMode": "design"}),
    )
    .await;
    let looks = std::fs::read_to_string(d.mocks.join("look.log")).unwrap();
    assert_eq!(looks.lines().skip(1).collect::<Vec<_>>(), ["none", "none"]);
    let argv = argv_lines(&d);
    assert_eq!(flag_value(&argv[1], "--add-dir"), None, "{}", argv[1]);
    let prompts = std::fs::read_to_string(d.mocks.join("prompts.log")).unwrap();
    assert!(!prompts.lines().nth(1).unwrap().contains(rule));
    let codex = std::fs::read_to_string(d.mocks.join("codex-prompt.txt")).unwrap();
    assert!(!codex.contains(rule));
    assert!(codex.contains("## Lint before you finish"), "a design turn");
}

/// Claude that says "hello", then holds its answer until `go` exists in
/// the mocks folder.
fn claude_held(dir: &std::path::Path) -> String {
    let dir = dir.display();
    format!(
        r#"{PROBES}
{PARSE_SESSION}
IFS= read -r line
printf '{{"type":"system","subtype":"init","session_id":"%s","model":"mock"}}\n' "$sid"
printf '{{"type":"assistant","message":{{"id":"m-%s","content":[{{"type":"text","text":"hello"}}]}}}}\n' "$$"
while [ ! -f "{dir}/go" ]; do {PARENT_ALIVE}; sleep 0.05; done
printf '{{"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn","usage":{{"input_tokens":1}}}}\n'
cat >/dev/null
"#
    )
}

/// A comment made in `conversation`, and the attachment a turn sends.
async fn comment(d: &Daemon, project: &str, conversation: &str) -> (String, Value) {
    let res = d
        .post(
            &format!("/api/projects/{project}/conversations/{conversation}/comments"),
            &json!({"filePath": "index.html", "selector": "h1", "label": "h1", "text": "Tea",
                    "note": "Make it green"}),
        )
        .await;
    assert_eq!(res.status().as_u16(), 200);
    let made: Value = res.json().await.unwrap();
    let id = made["comment"]["id"].as_str().unwrap().to_owned();
    let attachment = json!({"id": id, "order": 1, "filePath": "index.html", "selector": "h1",
                            "label": "h1", "currentText": "Tea", "comment": "Make it green"});
    (id, attachment)
}

async fn comment_status(d: &Daemon, project: &str, conversation: &str, id: &str) -> Value {
    let body = d
        .get_json(&format!(
            "/api/projects/{project}/conversations/{conversation}/comments"
        ))
        .await;
    body["comments"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == id)
        .unwrap()["status"]
        .clone()
}

async fn message(d: &Daemon, project: &str, conversation: &str, id: &str) -> Value {
    let body = d
        .get_json(&format!(
            "/api/projects/{project}/conversations/{conversation}/messages"
        ))
        .await;
    body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == id)
        .cloned()
        .unwrap()
}

/// A second request with the `assistantMessageId` of a turn already
/// recorded fails, and leaves that turn as it was: `end_unlaunched` only
/// finalizes a message of its own run.
#[cfg(unix)] // the mock agent is a `sh` script
#[tokio::test]
async fn a_run_reusing_a_finished_turns_assistant_message_id_leaves_it_alone() {
    let d = daemon().await;
    write_mock(&d.mocks, "claude", &claude_hello(&d.mocks));
    let (project, conversation) = d.project().await;
    let body = json!({"agentId": "claude", "projectId": project, "conversationId": conversation,
                      "message": "hi", "assistantMessageId": "turn-a"});
    let a = d.start(body.clone()).await;
    d.events(&a.run_id, None).await;
    let before = d.settled_messages(&project, &conversation).await;
    let res = d.post("/api/runs", &body).await;
    assert!(!res.status().is_success(), "{}", res.status());
    let kept = message(&d, &project, &conversation, "turn-a").await;
    assert_eq!(kept["runId"], a.run_id.as_str());
    assert_eq!(kept["runStatus"], "succeeded");
    assert_eq!(kept["content"], "hello");
    assert_eq!(d.settled_messages(&project, &conversation).await, before);
}

/// The same while the first turn still runs (a client sending again): its
/// message stays running and its comments applying, and it ends as it
/// would have.
#[cfg(unix)] // the mock agent is a `sh` script
#[tokio::test]
async fn a_run_reusing_a_running_turns_assistant_message_id_leaves_it_alone() {
    let d = daemon().await;
    write_mock(&d.mocks, "claude", &claude_held(&d.mocks));
    let (project, conversation) = d.project().await;
    let (cid, attachment) = comment(&d, &project, &conversation).await;
    let body = json!({"agentId": "claude", "projectId": project, "conversationId": conversation,
                      "message": "apply", "assistantMessageId": "turn-a",
                      "commentAttachments": [attachment]});
    let a = d.start(body.clone()).await;
    assert_eq!(
        comment_status(&d, &project, &conversation, &cid).await,
        "applying"
    );
    let res = d.post("/api/runs", &body).await;
    assert!(!res.status().is_success(), "{}", res.status());
    let held = message(&d, &project, &conversation, "turn-a").await;
    assert_eq!(held["runId"], a.run_id.as_str());
    assert_eq!(held["runStatus"], "running");
    assert_eq!(
        comment_status(&d, &project, &conversation, &cid).await,
        "applying"
    );
    std::fs::write(d.mocks.join("go"), b"").unwrap();
    assert_eq!(
        end_of(&d.events(&a.run_id, None).await)["status"],
        "succeeded"
    );
    d.settled_messages(&project, &conversation).await;
    let done = message(&d, &project, &conversation, "turn-a").await;
    assert_eq!(
        (&done["runStatus"], &done["content"]),
        (&json!("succeeded"), &json!("hello"))
    );
    assert_eq!(
        comment_status(&d, &project, &conversation, &cid).await,
        "resolved"
    );
}

/// A run whose turn is never recorded (`begin_turn` refuses its
/// `userMessageId`, its own `assistantMessageId` is new) has no turn of
/// its own: the comments it named, which another turn is applying, stay
/// applying. (Before, they went back to attached.)
#[cfg(unix)] // the mock agent is a `sh` script
#[tokio::test]
async fn a_run_failing_before_its_turn_leaves_the_comments_it_named_alone() {
    let d = daemon().await;
    write_mock(&d.mocks, "claude", &claude_held(&d.mocks));
    let (project, conversation) = d.project().await;
    let (cid, attachment) = comment(&d, &project, &conversation).await;
    let a = d
        .start(
            json!({"agentId": "claude", "projectId": project, "conversationId": conversation,
                      "message": "apply", "userMessageId": "user-a",
                      "commentAttachments": [attachment.clone()]}),
        )
        .await;
    assert_eq!(
        comment_status(&d, &project, &conversation, &cid).await,
        "applying"
    );
    let res = d
        .post(
            "/api/runs",
            &json!({"agentId": "claude", "projectId": project, "conversationId": conversation,
                    "message": "again", "userMessageId": "user-a",
                    "assistantMessageId": "turn-b", "commentAttachments": [attachment]}),
        )
        .await;
    assert!(!res.status().is_success(), "{}", res.status());
    assert_eq!(
        comment_status(&d, &project, &conversation, &cid).await,
        "applying"
    );
    let body = d
        .get_json(&format!(
            "/api/projects/{project}/conversations/{conversation}/messages"
        ))
        .await;
    assert!(!body.to_string().contains("turn-b"), "{body}");
    std::fs::write(d.mocks.join("go"), b"").unwrap();
    assert_eq!(
        end_of(&d.events(&a.run_id, None).await)["status"],
        "succeeded"
    );
}

/// Turn `a1` of run `r1` in a new project's conversation, and a run
/// `run_id` that answers as message `a1` with "hello there" (its first
/// delta stored), its `end` (`status`) in its log but not in its state.
fn turn_and_run_ended_on_disk(data: &std::path::Path, run_id: &str, status: RunStatus) {
    use od_contracts::{CreateProjectRequest, RunEndPayload};
    let store = od_store::Store::open(od_store::DataDir::new(data)).unwrap();
    let (_, conversation) = store
        .create_project(CreateProjectRequest {
            name: "p".into(),
            ..CreateProjectRequest::default()
        })
        .unwrap();
    store
        .begin_turn(&od_store::NewTurn {
            prepared_message: None,
            conversation_id: &conversation,
            user_message_id: "u1",
            assistant_message_id: "a1",
            content: "hi",
            attachments: &[],
            agent_id: "claude",
            run_id: "r1",
            skills: &[],
        })
        .unwrap();
    let runs = od_runs::Runs::new(store.data_dir().runs_dir());
    let (run, _) = runs
        .create_or_reuse(od_runs::RunMeta {
            run_id: run_id.into(),
            agent_id: "claude".into(),
            conversation_id: Some(conversation.clone()),
            assistant_message_id: Some("a1".into()),
            ..od_runs::RunMeta::default()
        })
        .unwrap();
    run.emit(sse::START, json!({"runId": run_id}));
    let first = json!({"type": "text_delta", "delta": "hello "});
    run.emit(sse::AGENT, first.clone());
    // `persist_run` stored the first delta, then the daemon stopped.
    store
        .append_event_batch("a1", run_id, 0, &[first], 2)
        .unwrap();
    run.emit(sse::AGENT, json!({"type": "text_delta", "delta": "there"}));
    run.finish(RunEndPayload {
        status,
        code: Some(0),
        signal: None,
        terminal_at: od_runs::now_ms(),
        artifact_paths: Vec::new(),
        resumable: false,
        retryable: false,
        failure_category: None,
        error: None,
        error_code: None,
        error_params: Vec::new(),
    });
    let state = store.data_dir().runs_dir().join(run_id).join("state.json");
    let text = std::fs::read_to_string(&state).unwrap();
    let saved = format!("\"status\": {}", serde_json::to_string(&status).unwrap());
    assert!(text.contains(&saved), "setup: {text}");
    std::fs::write(&state, text.replacen(&saved, "\"status\": \"running\"", 1)).unwrap();
}

async fn restart(data: &std::path::Path) -> (od_store::Store, std::sync::Arc<od_runs::Runs>) {
    let store = od_store::Store::open(od_store::DataDir::new(data)).unwrap();
    let lock = od_server::DaemonLock::acquire(data).unwrap();
    let runs = od_server::open_runs(&store, &lock).await.unwrap();
    (store, runs)
}

/// A crash mid-turn (`kill -9`) leaves the turn's look folder in the
/// system temp folder; the next start-up removes it, and leaves a folder of
/// a run it does not know (another data folder's daemon) alone (#443).
#[tokio::test]
async fn a_look_folder_left_by_a_crash_goes_at_start_up() {
    let tmp = tempfile::tempdir().unwrap();
    let ours = format!("r-look-{}", uuid::Uuid::new_v4().simple());
    let theirs = format!("r-other-{}", uuid::Uuid::new_v4().simple());
    turn_and_run_ended_on_disk(tmp.path(), &ours, RunStatus::Succeeded);
    let look = |run: &str| std::env::temp_dir().join(format!("contour-look-{run}.Ab12Cd"));
    for run in [&ours, &theirs] {
        std::fs::create_dir_all(look(run)).unwrap();
        std::fs::write(look(run).join("look-1.png"), b"png").unwrap();
    }
    let (_store, _runs) = restart(tmp.path()).await;
    let left = (look(&ours).exists(), look(&theirs).exists());
    let _ = std::fs::remove_dir_all(look(&theirs));
    assert_eq!(left, (false, true));
}

/// A turn whose daemon stopped before its checkpoint ended keeps no
/// `running` record: the next start-up ends it as none, and the bytes only
/// its start held go (#525).
#[tokio::test]
async fn a_checkpoint_left_running_by_a_crash_is_settled_at_start_up() {
    let tmp = tempfile::tempdir().unwrap();
    turn_and_run_ended_on_disk(tmp.path(), "r1", RunStatus::Succeeded);
    let store = od_store::Store::open(od_store::DataDir::new(tmp.path())).unwrap();
    let project = store.list_projects().unwrap().remove(0);
    let dir = store.project_root(&project).unwrap().dir;
    drop(store);
    // As a daemon killed mid-turn leaves it (written by hand: a start in
    // this process would be open in it).
    let digest = "ab".repeat(32);
    std::fs::create_dir_all(dir.join(".checkpoints/objects")).unwrap();
    std::fs::create_dir_all(dir.join(".checkpoints/turns")).unwrap();
    std::fs::write(dir.join(".checkpoints/objects").join(&digest), b"start").unwrap();
    let record = json!({
        "runId": "r1", "projectId": project.id, "startedAt": 1, "state": "running",
        "start": {"takenAtNs": 1, "files": [{"path": "a.css", "digest": digest,
            "stamp": {"size": 5, "mtimeNs": 1, "ctimeNs": 1, "ino": 1}}]}
    });
    std::fs::write(
        dir.join(".checkpoints/turns/r1.json"),
        serde_json::to_vec(&record).unwrap(),
    )
    .unwrap();
    let (store, _runs) = restart(tmp.path()).await;
    let cp = store.turn_checkpoint("r1").unwrap();
    assert_eq!(cp.state, od_contracts::CheckpointState::None);
    assert_eq!(cp.reason.as_deref(), Some("interrupted"));
    assert!(!dir.join(".checkpoints/objects").join(&digest).exists());
}

/// A copy a crash cut short goes at the next start-up (#439).
#[tokio::test]
async fn a_copy_cut_short_by_a_crash_goes_at_start_up() {
    let tmp = tempfile::tempdir().unwrap();
    let staged = tmp.path().join("projects/.copying-p1/f");
    std::fs::create_dir_all(&staged).unwrap();
    std::fs::write(staged.join("a.html"), b"x").unwrap();
    let (_store, _runs) = restart(tmp.path()).await;
    assert!(!tmp.path().join("projects/.copying-p1").exists());
}

/// The daemon stopped after a run's `end` reached its log but before the
/// run's state, or its message, said so: the next start-up records the
/// turn as the run ended (its reply, the events not yet stored), not as
/// failed by the restart.
#[tokio::test]
async fn a_turn_whose_run_ended_on_disk_is_recorded_at_start_up() {
    let tmp = tempfile::tempdir().unwrap();
    turn_and_run_ended_on_disk(tmp.path(), "r1", RunStatus::Succeeded);
    let (store, runs) = restart(tmp.path()).await;
    assert_eq!(runs.get("r1").unwrap().status(), RunStatus::Succeeded);
    let reply = store.get_message("a1").unwrap().unwrap();
    assert_eq!(reply.run_status, Some(RunStatus::Succeeded));
    assert_eq!(reply.content, "hello there");
    // Both deltas, the stored one and the one only in the log, stored once
    // as the reply's text (#444).
    let shown: String = od_store::chat::expand_text_spans(reply.events.clone(), &reply.content)
        .iter()
        .filter_map(|e| e["delta"].as_str())
        .collect();
    assert_eq!(shown, "hello there");
    assert!(
        reply.events.iter().all(|e| e["type"] != "text_delta"),
        "{:?}",
        reply.events
    );
    assert_eq!(reply.last_run_event_id, Some(4));
    // Recorded once: a second start-up changes nothing.
    drop((store, runs));
    let (store, _runs) = restart(tmp.path()).await;
    assert_eq!(store.get_message("a1").unwrap().unwrap(), reply);
}

/// Only the run's own turn, and only while it is still running: a run
/// naming another run's message, or a turn already recorded, is left alone.
#[tokio::test]
async fn a_run_ended_on_disk_records_only_its_own_running_turn() {
    // Message `a1` is run `r1`'s; `r2` names it too.
    let tmp = tempfile::tempdir().unwrap();
    turn_and_run_ended_on_disk(tmp.path(), "r2", RunStatus::Succeeded);
    let (store, _runs) = restart(tmp.path()).await;
    let reply = store.get_message("a1").unwrap().unwrap();
    // The sweep's verdict for a turn whose run nobody recorded.
    assert_eq!(reply.run_status, Some(RunStatus::Failed));
    assert_eq!(reply.content, "");

    // A turn already recorded as canceled keeps it.
    let tmp = tempfile::tempdir().unwrap();
    turn_and_run_ended_on_disk(tmp.path(), "r1", RunStatus::Succeeded);
    let store = od_store::Store::open(od_store::DataDir::new(tmp.path())).unwrap();
    store
        .finish_assistant_message("a1", "kept", RunStatus::Canceled, 2)
        .unwrap();
    drop(store);
    let (store, _runs) = restart(tmp.path()).await;
    let reply = store.get_message("a1").unwrap().unwrap();
    assert_eq!(
        (reply.run_status, reply.content.as_str()),
        (Some(RunStatus::Canceled), "kept")
    );
}
