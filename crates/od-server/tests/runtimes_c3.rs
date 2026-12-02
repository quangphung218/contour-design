//! Track C3 through the daemon: the added agents in `GET /api/agents`,
//! `POST /api/agents/:id/detect` for one agent, and how a run hands MCP
//! servers to Amp.

#![allow(clippy::unwrap_used)] // tests fail loudly by design
#![cfg(unix)]

use crate::common;

use common::{PROBES, write_mock};
use serde_json::{Value, json};

const ADDED: [&str; 5] = ["qoder", "amp", "pi", "aider", "antigravity"];

/// Whether setup step 2 (an agent found) is recorded.
async fn agent_found(d: &common::Daemon) -> bool {
    let usage = d.get_json("/api/usage").await;
    usage["setup"]["steps"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["step"] == "agent_found")
}

async fn detect(d: &common::Daemon, id: &str) -> (u16, Value) {
    let res = d
        .post(&format!("/api/agents/{id}/detect"), &json!({}))
        .await;
    (res.status().as_u16(), res.json().await.unwrap())
}

#[tokio::test]
async fn the_added_agents_are_detected() {
    let d = common::daemon().await;
    write_mock(&d.mocks, "qodercli", "echo 'qodercli 0.1.48'\n");
    let agents = d.get_json("/api/agents").await;
    let list = agents["agents"].as_array().unwrap();
    for id in ADDED {
        assert!(list.iter().any(|a| a["id"] == id), "{id} missing");
    }
    for (id, _) in od_contracts::RETIRED_AGENTS {
        assert!(!list.iter().any(|a| a["id"] == id), "{id} is retired");
    }
    let get = |id: &str| list.iter().find(|a| a["id"] == id).unwrap().clone();
    assert_eq!(get("qoder")["available"], true);
    assert_eq!(get("qoder")["version"], "qodercli 0.1.48");
    assert_eq!(get("aider")["available"], false);
    assert_eq!(get("pi")["supportsResume"], true);
}

#[tokio::test]
async fn one_agent_is_detected_alone() {
    let d = common::daemon().await;
    write_mock(&d.mocks, "qodercli", "echo 'qodercli 0.1.48'\n");
    let (status, body) = detect(&d, "qoder").await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["agent"]["available"], true, "{body}");
    // Found here, with no `GET /api/agents` since: setup step 2.
    assert!(agent_found(&d).await);
    let (status, body) = detect(&d, "claude").await;
    assert_eq!(
        (status, body["agent"]["id"].as_str()),
        (200, Some("claude"))
    );
    // An unknown or retired agent is a 404.
    for id in ["no-such-agent", "deepseek-harness"] {
        let (status, _) = detect(&d, id).await;
        assert_eq!(status, 404, "{id}");
    }
}

/// Logs the env var `var` and whether `--mcp-config` was passed. `read`
/// takes the prompt: `cat` for plain stdin, one line for stream-json
/// (whose stdin stays open until the result).
fn mcp_mock(log: &std::path::Path, var: &str, read: &str, out: &str) -> String {
    format!(
        r#"{PROBES}
case " $* " in *" --mcp-config "*) echo "MCP_CONFIG" >> "{log}";; esac
printf 'ENV:%s\n' "${var}" >> "{log}"
printf 'OPENCODE:%s\n' "$OPENCODE_CONFIG_CONTENT" >> "{log}"
{read}
{out}
"#,
        log = log.display()
    )
}

#[tokio::test]
async fn amp_gets_no_mcp_config() {
    let d = common::daemon().await;
    let res = d
        .http
        .put(format!("{}/api/mcp/servers", d.base))
        .json(&json!({"servers": [{"id": "files", "transport": "stdio", "command": "/bin/true"}]}))
        .send()
        .await
        .unwrap();
    assert!(res.status().is_success());
    let log = d.tmp.path().join("agent.log");
    let claude_end = r#"echo '{"type":"assistant","message":{"id":"m1","content":[{"type":"text","text":"ok"}]}}'
echo '{"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn"}'"#;
    write_mock(
        &d.mocks,
        "amp",
        &mcp_mock(&log, "NONE", "cat > /dev/null", claude_end),
    );
    let (project, conversation) = d.project().await;
    let run = d
        .start(json!({"agentId": "amp", "projectId": project, "conversationId": conversation, "message": "hi"}))
        .await;
    let events = d.events(&run.run_id, None).await;
    assert_eq!(common::end_of(&events)["status"], "succeeded");
    d.settled_messages(&project, &conversation).await;
    let text = std::fs::read_to_string(&log).unwrap();
    assert!(!text.contains("MCP_CONFIG"), "amp takes no --mcp-config");
}

#[tokio::test]
async fn byok_is_detected_once_a_key_is_saved() {
    let d = common::daemon().await;
    let (_, body) = detect(&d, "byok").await;
    assert_eq!(body["agent"]["available"], false, "{body}");
    let res = d
        .http
        .put(format!("{}/api/app-config", d.base))
        .json(&json!({ "byok": {"protocol": "anthropic", "apiKey": "sk-ant-e2e-1234"} }))
        .send()
        .await
        .unwrap();
    assert!(res.status().is_success(), "{}", res.text().await.unwrap());
    let (_, body) = detect(&d, "byok").await;
    assert_eq!(body["agent"]["available"], true, "{body}");
    assert!(!agent_found(&d).await, "a saved key is not an agent found");
}
