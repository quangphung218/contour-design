//! Run stream decoding (spec 2.2) over the `od-contracts` wire types.
//!
//! Decoding is lenient on purpose: unknown event types and malformed frames
//! become [`RunFrame::Ignored`] so a newer daemon never breaks an older UI.

use serde::Deserialize;

pub use od_contracts::{
    AgentEvent, AgentInfo, AgentsResponse, ChatRequest, ConversationsResponse, CreateRunResponse,
    FailureCategory, FileNotSent, Message, MessageRole, MessagesResponse, NotSentReason,
    RunEndPayload, RunErrorPayload, RunStartPayload, RunStatus,
};

/// One decoded SSE frame of `GET /api/runs/:id/events`.
#[derive(Debug, Clone, PartialEq)]
pub enum RunFrame {
    Start(RunStartPayload),
    Agent(AgentEvent),
    Error(String),
    /// The run was cut off because Contour closed or went away (the
    /// daemon's `DAEMON_RESTART` error): the turn's status line says so,
    /// with no error block of its own (UI-008).
    AppClosed,
    End(RunEndPayload),
    /// `stdout`, `stderr`, `diagnostic`, retries and malformed frames.
    Ignored,
}

/// Decodes one SSE frame from its event name and `data` line.
#[must_use]
pub fn decode_frame(event: &str, data: &str) -> RunFrame {
    let decoded = match event {
        "start" => serde_json::from_str(data).map(RunFrame::Start),
        "agent" => serde_json::from_str(data).map(RunFrame::Agent),
        "error" => serde_json::from_str::<RunErrorPayload>(data).map(|e| {
            if e.code.as_deref() == Some(od_contracts::DAEMON_RESTART_CODE) {
                RunFrame::AppClosed
            } else {
                RunFrame::Error(error_text(e.code.as_deref(), &e.params, e.message))
            }
        }),
        "end" => serde_json::from_str(data).map(RunFrame::End),
        _ => return RunFrame::Ignored,
    };
    decoded.unwrap_or(RunFrame::Ignored)
}

/// What the user reads of a run's error: its `code` in their language
/// (#659, #660, #689, #706), else the daemon's or agent's own `message`, as
/// a run stored before its cause had a code has.
fn error_text(code: Option<&str>, params: &[String], message: String) -> String {
    use crate::i18n::{T, t, tf};
    let page = |key| match params.first() {
        Some(page) => tf(key, &[page]),
        None => message.clone(),
    };
    let named = |key| match params {
        [name, pages] => tf(key, &[name, pages]),
        _ => message.clone(),
    };
    // What the provider said, or its address, after the words of the UI.
    let provider = |key| match params.first().filter(|d| !d.trim().is_empty()) {
        Some(detail) => format!("{} {}", t(key), tf(T::RunErrorDetail, &[detail])),
        None => t(key).to_owned(),
    };
    match code {
        Some(od_contracts::OUTPUT_LIMIT_CODE) => t(T::RunOutputLimit).to_owned(),
        Some(od_contracts::REPLY_CUT_CODE) => t(T::RunReplyCut).to_owned(),
        Some(od_contracts::EMPTY_REPLY_CODE) => t(T::RunEmptyReply).to_owned(),
        Some(od_contracts::REPLY_REFUSED_CODE) => t(T::RunReplyRefused).to_owned(),
        Some(od_contracts::PAGE_TOO_LARGE_CODE) => page(T::RunPageTooLarge),
        Some(od_contracts::PAGES_TOO_LARGE_CODE) => page(T::RunPagesTooLarge),
        Some(od_contracts::PAGE_NAME_TAKEN_CODE) => named(T::RunPageNameTaken),
        Some(od_contracts::PAGE_NAME_SHARED_CODE) => named(T::RunPageNameShared),
        Some(od_contracts::PAGE_HOLDS_TAG_CODE) => page(T::RunPageHoldsTag),
        Some(od_contracts::PAGE_UNREADABLE_CODE) => page(T::RunPageUnreadable),
        Some(od_contracts::PAGE_CHANGED_CODE) => page(T::RunPageChanged),
        Some(od_contracts::PAGE_NOT_SENT_CODE) => page(T::RunPageNotSent),
        Some(od_contracts::PROVIDER_UNREACHABLE_CODE) => provider(T::RunProviderUnreachable),
        Some(od_contracts::PROVIDER_LOST_CODE) => provider(T::RunProviderLost),
        Some(od_contracts::PROVIDER_KEY_CODE) => provider(T::RunProviderKey),
        Some(od_contracts::PROVIDER_DENIED_CODE) => provider(T::RunProviderDenied),
        Some(od_contracts::PROVIDER_CREDIT_CODE) => provider(T::RunProviderCredit),
        Some(od_contracts::PROVIDER_LIMIT_CODE) => provider(T::RunProviderLimit),
        Some(od_contracts::PROVIDER_DOWN_CODE) => provider(T::RunProviderDown),
        Some(od_contracts::PROVIDER_REQUEST_CODE) => provider(T::RunProviderRequest),
        Some(od_contracts::PROVIDER_NO_ADDRESS_CODE) => provider(T::RunProviderNoAddress),
        Some(od_contracts::PROVIDER_NO_KEY_CODE) => provider(T::RunProviderNoKey),
        Some(od_contracts::PROVIDER_SILENT_CODE) => page(T::RunProviderSilent),
        _ => message,
    }
}

/// What the user reads of the files a request did not hold: one line for
/// each cause, in the order the causes come up. `more` are not named.
#[must_use]
pub fn not_sent_lines(files: &[FileNotSent], more: usize) -> Vec<String> {
    use crate::i18n::{T, tf};
    let mut causes: Vec<(NotSentReason, Vec<&str>)> = Vec::new();
    for f in files {
        match causes.iter_mut().find(|(reason, _)| *reason == f.reason) {
            Some((_, paths)) => paths.push(&f.path),
            None => causes.push((f.reason, vec![&f.path])),
        }
    }
    let last = causes.len().saturating_sub(1);
    let line = |(at, (reason, paths)): (usize, (NotSentReason, Vec<&str>))| {
        let mut names = paths.join(", ");
        if more > 0 && at == last {
            names.push_str(&format!(" +{more}"));
        }
        let key = match reason {
            NotSentReason::NotText => T::FilesNotText,
            NotSentReason::TooLarge => T::FilesTooLarge,
            NotSentReason::NoRoom => T::FilesNoRoom,
            NotSentReason::Unreadable => T::FilesNotReadable,
            NotSentReason::HoldsTag => T::FilesHoldTag,
        };
        tf(key, &[&names])
    };
    causes.into_iter().enumerate().map(line).collect()
}

/// The error a run ended with, as the chat shows it. None for a run
/// Contour's going away cut off (UI-008) or its quitting stopped
/// (QA-114): its status line tells that.
#[must_use]
pub fn end_error(end: &RunEndPayload) -> Option<String> {
    if matches!(
        end.failure_category,
        Some(FailureCategory::DaemonRestart | FailureCategory::AppQuit)
    ) {
        return None;
    }
    let error = end.error.clone().filter(|e| !e.is_empty())?;
    Some(error_text(
        end.error_code.as_deref(),
        &end.error_params,
        error,
    ))
}

/// What a finished run's whole SSE log (`GET /api/runs/:id/events`) says
/// about how it went: the agent's `stderr` in order, and the error it
/// ended with. A stored turn keeps neither, only the agent's events.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunRecord {
    pub stderr: String,
    pub error: Option<String>,
    /// Why it failed, when the daemon said.
    pub failure: Option<FailureCategory>,
}

#[must_use]
pub fn run_record(sse: &str) -> RunRecord {
    let mut record = RunRecord::default();
    for frame in sse.replace("\r\n", "\n").split("\n\n") {
        let mut event = "";
        let mut data = Vec::new();
        for line in frame.lines() {
            if let Some(name) = line.strip_prefix("event:") {
                event = name.trim();
            } else if let Some(d) = line.strip_prefix("data:") {
                data.push(d.strip_prefix(' ').unwrap_or(d));
            }
        }
        let data = data.join("\n");
        if event == "stderr" {
            if let Ok(p) = serde_json::from_str::<od_contracts::RunChunkPayload>(&data) {
                record.stderr.push_str(&p.chunk);
            }
            continue;
        }
        match decode_frame(event, &data) {
            RunFrame::Error(message) => record.error = Some(message),
            RunFrame::AppClosed => record.failure = Some(FailureCategory::DaemonRestart),
            RunFrame::End(end) => {
                if let Some(error) = end_error(&end) {
                    record.error = Some(error);
                }
                record.failure = end.failure_category;
            }
            _ => {}
        }
    }
    record
}

/// `file-changed` payload of `GET /api/projects/:id/events`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FileChanged {
    pub path: String,
    #[serde(default)]
    pub kind: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_log_cut_short_by_contour_closing_keeps_the_cause() {
        let sse = "id: 1\nevent: start\ndata: {\"runId\":\"r\"}\n\n\
                   id: 2\nevent: error\ndata: {\"message\":\"the daemon restarted while this run was in progress\",\"code\":\"DAEMON_RESTART\"}\n\n\
                   id: 3\nevent: end\ndata: {\"status\":\"failed\",\"code\":null,\"terminalAt\":1,\"failureCategory\":\"daemon_restart\",\"error\":\"daemon restarted\"}\n\n";
        let record = run_record(sse);
        assert_eq!(
            record.failure,
            Some(od_contracts::FailureCategory::DaemonRestart)
        );
        // UI-008: no raw "daemon restarted" error; the status line tells it.
        assert_eq!(record.error, None);
    }

    #[test]
    fn a_run_log_gives_back_the_agents_stderr_and_its_error() {
        let sse = "id: 1\nevent: start\ndata: {\"runId\":\"r\"}\n\n\
                   id: 2\nevent: stderr\ndata: {\"chunk\":\"Error: ENOSPC\\n\"}\n\n\
                   id: 3\nevent: stdout\ndata: {\"chunk\":\"not this\\n\"}\n\n\
                   id: 4\nevent: stderr\ndata: {\"chunk\":\"    at w (node:fs:1:2)\\n\"}\n\n\
                   id: 5\nevent: end\ndata: {\"status\":\"failed\",\"code\":1,\"terminalAt\":1,\"error\":\"Error: ENOSPC\"}\n\n";
        assert_eq!(
            run_record(sse),
            RunRecord {
                stderr: "Error: ENOSPC\n    at w (node:fs:1:2)\n".into(),
                error: Some("Error: ENOSPC".into()),
                failure: None,
            }
        );
        let ok = "event: end\ndata: {\"status\":\"succeeded\",\"code\":0,\"terminalAt\":1}\n\n";
        assert_eq!(run_record(ok), RunRecord::default());
    }

    /// #659, #660: the same words live (`error`, `end`) and from the log of
    /// a turn reopened, in the user's language; the file is named.
    #[test]
    fn a_shared_name_is_said_with_its_pages() {
        use crate::i18n::{T, tf};
        for (code, key) in [
            ("PAGE_NAME_SHARED", T::RunPageNameShared),
            ("PAGE_NAME_TAKEN", T::RunPageNameTaken),
        ] {
            let error = |params: &str| {
                decode_frame(
                    "error",
                    &format!(r#"{{"message":"raw","code":"{code}","params":{params}}}"#),
                )
            };
            assert_eq!(
                error(r#"["a.html","en/a.html, vi/a.html"]"#),
                RunFrame::Error(tf(key, &["a.html", "en/a.html, vi/a.html"]))
            );
            assert_eq!(error(r#"["a.html"]"#), RunFrame::Error("raw".into()));
        }
    }

    #[test]
    fn a_coded_error_is_worded_for_the_user() {
        use crate::i18n::{T, t, tf};
        let cases = [
            ("OUTPUT_LIMIT", t(T::RunOutputLimit).to_owned()),
            ("REPLY_CUT", t(T::RunReplyCut).to_owned()),
            ("EMPTY_REPLY", t(T::RunEmptyReply).to_owned()),
            ("REPLY_REFUSED", t(T::RunReplyRefused).to_owned()),
            ("PAGE_TOO_LARGE", tf(T::RunPageTooLarge, &["a.html"])),
            ("PAGES_TOO_LARGE", tf(T::RunPagesTooLarge, &["a.html"])),
            ("PAGE_HOLDS_TAG", tf(T::RunPageHoldsTag, &["a.html"])),
            ("PAGE_UNREADABLE", tf(T::RunPageUnreadable, &["a.html"])),
            ("PAGE_CHANGED", tf(T::RunPageChanged, &["a.html"])),
            ("PAGE_NOT_SENT", tf(T::RunPageNotSent, &["a.html"])),
            ("NEWER_CODE", "raw words".to_owned()),
        ];
        for (code, want) in cases {
            let error = format!(r#"{{"message":"raw words","code":"{code}","params":["a.html"]}}"#);
            assert_eq!(decode_frame("error", &error), RunFrame::Error(want.clone()));
            let log = format!(
                "event: end\ndata: {{\"status\":\"failed\",\"code\":null,\"terminalAt\":1,\"error\":\"raw words\",\"errorCode\":\"{code}\",\"errorParams\":[\"a.html\"]}}\n\n"
            );
            assert_eq!(run_record(&log).error, Some(want));
        }
    }

    /// #706: a failure of the provider is told in the language of the UI,
    /// with what the provider said after it. A run stored before it had a
    /// code still shows its message.
    #[test]
    fn a_provider_failure_is_told_in_the_language_of_the_ui() {
        use crate::i18n::{Locale, T, set_locale};
        let cases = [
            ("PROVIDER_UNREACHABLE", T::RunProviderUnreachable),
            ("PROVIDER_LOST", T::RunProviderLost),
            ("PROVIDER_KEY", T::RunProviderKey),
            ("PROVIDER_DENIED", T::RunProviderDenied),
            ("PROVIDER_CREDIT", T::RunProviderCredit),
            ("PROVIDER_LIMIT", T::RunProviderLimit),
            ("PROVIDER_DOWN", T::RunProviderDown),
            ("PROVIDER_REQUEST", T::RunProviderRequest),
            ("PROVIDER_NO_ADDRESS", T::RunProviderNoAddress),
            ("PROVIDER_NO_KEY", T::RunProviderNoKey),
        ];
        let error = |rest: &str| {
            let frame = decode_frame("error", &format!(r#"{{"message":"raw words"{rest}}}"#));
            let RunFrame::Error(text) = frame else {
                panic!("{rest}: {frame:?}");
            };
            text
        };
        for locale in [Locale::En, Locale::Vi] {
            set_locale(locale);
            for (code, key) in cases {
                let words = key.text(locale);
                assert_eq!(error(&format!(r#","code":"{code}""#)), words);
                let told = error(&format!(r#","code":"{code}","params":["HTTP 1: x"]"#));
                let detail = T::RunErrorDetail.text(locale).replace("{0}", "HTTP 1: x");
                assert_eq!(told, format!("{words} {detail}"));
            }
            let silent = T::RunProviderSilent.text(locale).replace("{0}", "90");
            let told = error(r#","code":"PROVIDER_SILENT","params":["90"]"#);
            assert_eq!(told, silent);
            assert_eq!(error(""), "raw words");
        }
        set_locale(Locale::En);
    }

    #[test]
    fn decodes_known_frames() {
        assert_eq!(
            decode_frame("agent", r#"{"type":"text_delta","delta":"Hi"}"#),
            RunFrame::Agent(AgentEvent::TextDelta { delta: "Hi".into() })
        );
        let RunFrame::Start(start) = decode_frame(
            "start",
            r#"{"runId":"r1","agentId":"claude","bin":"claude","protocolVersion":1}"#,
        ) else {
            panic!("start frame");
        };
        assert_eq!(start.run_id, "r1");
        assert_eq!(start.agent_id, "claude");
        let RunFrame::End(end) =
            decode_frame("end", r#"{"status":"canceled","code":null,"terminalAt":1}"#)
        else {
            panic!("end frame");
        };
        assert_eq!(end.status, RunStatus::Canceled);
        assert_eq!(end.error, None);
        assert_eq!(
            decode_frame("error", r#"{"message":"boom","code":"x"}"#),
            RunFrame::Error("boom".into())
        );
    }

    #[test]
    fn tolerates_unknown_and_malformed() {
        assert_eq!(
            decode_frame("agent", r#"{"type":"not_a_type","x":3}"#),
            RunFrame::Ignored
        );
        assert_eq!(decode_frame("agent", "not json"), RunFrame::Ignored);
        assert_eq!(
            decode_frame("stdout", r#"{"chunk":"x"}"#),
            RunFrame::Ignored
        );
    }
}
