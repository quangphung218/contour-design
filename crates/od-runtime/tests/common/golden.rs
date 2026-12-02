//! What the golden tests of the M6 and C3 runtimes share: their fixtures,
//! a replay of one recording through a parser, the golden files, and the
//! events picked out of a replay.

#![allow(dead_code)] // each test binary uses a subset

use od_contracts::AgentEvent;
use od_runtime::def::StreamFormat;
use od_runtime::parse::{SessionContext, StreamParser, parser_for};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

pub fn ctx() -> SessionContext {
    SessionContext {
        prompt: "Build a landing page".to_owned(),
        cwd: PathBuf::from("/proj"),
        request_id: "req-1".to_owned(),
        ..SessionContext::default()
    }
}

/// Feeds a recording line by line, collecting events and stdin writes.
pub fn replay(
    format: StreamFormat,
    ctx: &SessionContext,
    file: &str,
) -> (Vec<AgentEvent>, Vec<String>) {
    let text = std::fs::read_to_string(fixtures().join(file)).unwrap();
    let mut parser: Box<dyn StreamParser> = parser_for(format, ctx);
    let mut events = Vec::new();
    let mut writes = parser.take_writes();
    for line in text.lines() {
        parser.line(line, &mut events);
        writes.extend(parser.take_writes());
    }
    parser.finish(&mut events);
    (events, writes)
}

pub fn check_lines(golden: &Path, actual: &str) {
    if std::env::var_os("OD_UPDATE_GOLDEN").is_some() {
        std::fs::write(golden, actual).unwrap();
        return;
    }
    let expected = std::fs::read_to_string(golden)
        .unwrap_or_else(|_| panic!("missing golden {}", golden.display()));
    for (i, (a, e)) in actual.lines().zip(expected.lines()).enumerate() {
        assert_eq!(a, e, "{}: line {i} differs", golden.display());
    }
    assert_eq!(
        actual.lines().count(),
        expected.lines().count(),
        "{}: line count differs",
        golden.display()
    );
}

/// One JSON line per event, as the goldens hold them.
pub fn jsonl(events: &[AgentEvent]) -> String {
    events
        .iter()
        .map(|e| serde_json::to_string(e).unwrap() + "\n")
        .collect()
}

/// Checks `events` (a snapshot, one line per event) against the
/// `<name>.events.jsonl` golden, and `writes` against `<name>.writes.jsonl`.
pub fn check_golden_with(name: &str, events: &str, writes: &[String]) {
    let golden = fixtures().join("golden");
    check_lines(&golden.join(format!("{name}.events.jsonl")), events);
    if !writes.is_empty() {
        check_lines(
            &golden.join(format!("{name}.writes.jsonl")),
            &writes.concat(),
        );
    }
}

pub fn text(events: &[AgentEvent]) -> String {
    events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::TextDelta { delta } => Some(delta.as_str()),
            _ => None,
        })
        .collect()
}

pub fn tool_uses(events: &[AgentEvent]) -> Vec<(String, String, Value)> {
    events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::ToolUse { id, name, input } => {
                Some((id.clone(), name.clone(), input.clone()))
            }
            _ => None,
        })
        .collect()
}

pub fn tool_results(events: &[AgentEvent]) -> Vec<(String, bool)> {
    events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::ToolResult {
                tool_use_id,
                is_error,
                ..
            } => Some((tool_use_id.clone(), *is_error)),
            _ => None,
        })
        .collect()
}

pub fn session_ids(events: &[AgentEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::Status {
                session_id: Some(id),
                ..
            } => Some(id.clone()),
            _ => None,
        })
        .collect()
}

pub fn errors(events: &[AgentEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::Error { message, .. } => Some(message.clone()),
            _ => None,
        })
        .collect()
}

pub fn frames(writes: &[String]) -> Vec<Value> {
    writes
        .iter()
        .map(|w| {
            assert!(w.ends_with('\n'), "one frame per line: {w:?}");
            serde_json::from_str(w.trim_end()).unwrap()
        })
        .collect()
}

pub fn thinking(events: &[AgentEvent]) -> String {
    events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::ThinkingDelta { delta } => Some(delta.as_str()),
            _ => None,
        })
        .collect()
}

pub fn tool_names(events: &[AgentEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::ToolUse { name, .. } => Some(name.clone()),
            _ => None,
        })
        .collect()
}
