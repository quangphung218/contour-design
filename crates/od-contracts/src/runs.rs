//! Runs, agents, conversations and the normalized agent event union
//! (spec 2.2, 2.3).

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// `protocolVersion` carried on every `start` event.
pub const RUN_PROTOCOL_VERSION: u32 = 1;

/// SSE event names of a run stream (spec 2.2).
pub mod sse {
    pub const START: &str = "start";
    pub const RUN_RETRY_ATTEMPTED: &str = "run_retry_attempted";
    pub const AGENT: &str = "agent";
    pub const STDOUT: &str = "stdout";
    pub const STDERR: &str = "stderr";
    pub const DIAGNOSTIC: &str = "diagnostic";
    pub const ERROR: &str = "error";
    pub const END: &str = "end";
}

/// The normalized payload of an `agent` SSE event, the same for every CLI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum AgentEvent {
    #[serde(rename_all = "camelCase")]
    Status {
        label: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ttft_ms: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    TextDelta {
        delta: String,
    },
    ThinkingStart,
    ThinkingDelta {
        delta: String,
    },
    ThinkingTokens {
        tokens: f64,
    },
    ToolUse {
        id: String,
        name: String,
        input: Value,
    },
    #[serde(rename_all = "camelCase")]
    ToolResult {
        tool_use_id: String,
        content: String,
        is_error: bool,
    },
    ToolInputDelta {
        id: String,
        name: String,
        delta: String,
    },
    /// A file-writing tool call still streaming its arguments: the file it
    /// writes (complete, read from the first bytes) and how many bytes of
    /// arguments have arrived so far. Live only, never stored; the call's
    /// `tool_use` with the same `id` supersedes it.
    ToolInFlight {
        id: String,
        name: String,
        path: String,
        bytes: u64,
    },
    /// One per main-stream assistant message; sub-agent frames never fire it.
    #[serde(rename_all = "camelCase")]
    TurnEnd {
        stop_reason: String,
    },
    #[serde(rename_all = "camelCase")]
    Usage {
        #[serde(default)]
        usage: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cost_usd: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stop_reason: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        is_error: bool,
    },
    #[serde(rename_all = "camelCase")]
    RequestUsage {
        request_id: String,
        usage: Value,
    },
    /// An error the agent reported in-stream. The engine turns it into the
    /// run's `error` SSE event, not an `agent` event.
    Error {
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        terminal: bool,
    },
    /// Tool-loop guard warning or stop (spec 2.3).
    #[serde(rename_all = "camelCase")]
    ToolLoop {
        kind: ToolLoopKind,
        count: u32,
        tool_name: String,
        stopped: bool,
    },
    /// Design Jury state, emitted by the daemon (not a CLI) as the
    /// critique protocol streams in; the latest one wins.
    Critique {
        report: crate::CritiqueReport,
    },
    /// The agent's follow-up suggestions for the turn it finished, read
    /// by the daemon from its keyed `<od-next>` markers
    /// ([`crate::next_step`]); emitted once, before `end`, when there are
    /// any.
    NextSteps {
        suggestions: Vec<String>,
    },
    /// The files the user gave this turn that the request of an API-key run
    /// does not hold (#690): its model has not seen them. Emitted once,
    /// before the provider is asked.
    FilesNotSent {
        files: Vec<FileNotSent>,
        /// How many more there are.
        #[serde(default, skip_serializing_if = "is_zero")]
        more: usize,
    },
    /// A media generation of this run (track C2), emitted by the daemon
    /// when the agent calls the media tool; the latest per task wins.
    Media {
        task: crate::MediaTask,
    },
    /// A stdout line the parser did not recognise, bounded in length.
    Raw {
        line: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        truncated: bool,
    },
}

/// serde asks for a reference.
#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// A file of [`AgentEvent::FilesNotSent`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileNotSent {
    /// Its path in the project; as the client sent it when no file of the
    /// project is there.
    pub path: String,
    pub reason: NotSentReason,
}

/// Why a request does not hold a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotSentReason {
    /// An image, a PDF, an Office file, text that is not UTF-8.
    NotText,
    /// Too large even alone.
    TooLarge,
    /// It did not fit beside the other files.
    NoRoom,
    /// Not there, a link, a folder, no permission, outside the project.
    Unreadable,
    /// It holds the tag that ends a file in an answer, and the turn could
    /// replace it ([`PAGE_HOLDS_TAG_CODE`]).
    HoldsTag,
}

impl AgentEvent {
    /// Whether the user saw output: text, thinking or a tool call. Retry is
    /// only allowed while this has never been true (spec 2.3).
    #[must_use]
    pub fn is_visible_output(&self) -> bool {
        match self {
            Self::TextDelta { delta } | Self::ThinkingDelta { delta } => !delta.is_empty(),
            Self::ToolUse { .. } | Self::ToolResult { .. } => true,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolLoopKind {
    /// N tool errors in a row.
    ConsecutiveErrors,
    /// The same failing action repeated N times.
    RepeatedAction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Running,
    Succeeded,
    Failed,
    Canceled,
}

impl RunStatus {
    #[must_use]
    pub fn is_terminal(self) -> bool {
        !matches!(self, Self::Running)
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Canceled => "canceled",
        }
    }
}

/// `error.code` of a run (and of its stored turn) that the daemon found
/// running at startup: Contour closed or crashed mid-run
/// ([`FailureCategory::DaemonRestart`]).
pub const DAEMON_RESTART_CODE: &str = "DAEMON_RESTART";

/// `error.code` of the event a turn stopped by Contour quitting keeps with
/// its stored events ([`FailureCategory::AppQuit`]), so the chat says so
/// when the turn is opened again (QA-114).
pub const APP_QUIT_CODE: &str = "APP_QUIT";

/// `error.code` of a run whose answer stopped at the model's output limit
/// (#660). No file is written from a part of an answer.
pub const OUTPUT_LIMIT_CODE: &str = "OUTPUT_LIMIT";

/// `error.code` of a run whose provider ended the answer before it was
/// complete (#660).
pub const REPLY_CUT_CODE: &str = "REPLY_CUT";

/// `error.code` of a run whose answer ended well with nothing to read
/// (#689): no text, or only the model's thinking.
pub const EMPTY_REPLY_CODE: &str = "EMPTY_REPLY";

/// `error.code` of a run whose request or answer the provider refused: its
/// content filter, or the model's refusal (#689).
pub const REPLY_REFUSED_CODE: &str = "REPLY_REFUSED";

/// `error.code` of an API-key run whose provider Contour could not connect
/// to (#706). This one and those below hold at most one of `params`: a
/// detail to show after the words of the UI, never with the API key in it.
/// Here it is the address (scheme, host and port).
pub const PROVIDER_UNREACHABLE_CODE: &str = "PROVIDER_UNREACHABLE";

/// The connection stopped in the middle of the answer; no detail.
pub const PROVIDER_LOST_CODE: &str = "PROVIDER_LOST";

/// The provider does not know the key (HTTP 401); the detail is its text.
pub const PROVIDER_KEY_CODE: &str = "PROVIDER_KEY";

/// The key may not do this (HTTP 403); the detail is the provider's text.
pub const PROVIDER_DENIED_CODE: &str = "PROVIDER_DENIED";

/// The account has no credit left (HTTP 402, or as the body says); the detail
/// is the provider's text.
pub const PROVIDER_CREDIT_CODE: &str = "PROVIDER_CREDIT";

/// Too many requests for now (HTTP 429); the detail is the provider's text.
pub const PROVIDER_LIMIT_CODE: &str = "PROVIDER_LIMIT";

/// An error on the provider's side (HTTP 5xx, or one it names in no known
/// way); the detail is its text.
pub const PROVIDER_DOWN_CODE: &str = "PROVIDER_DOWN";

/// The provider did not take the request (any other HTTP status: a wrong
/// model or address); the detail is its text.
pub const PROVIDER_REQUEST_CODE: &str = "PROVIDER_REQUEST";

/// Azure OpenAI is set up with no resource address; no detail.
pub const PROVIDER_NO_ADDRESS_CODE: &str = "PROVIDER_NO_ADDRESS";

/// No API key is saved; no detail.
pub const PROVIDER_NO_KEY_CODE: &str = "PROVIDER_NO_KEY";

/// The provider sent nothing for the idle timeout; `params`: its seconds.
pub const PROVIDER_SILENT_CODE: &str = "PROVIDER_SILENT";

/// `error.code` of an API-key run that would replace a page too large to
/// send to the model (#659); `params`: the page. So are the five below.
pub const PAGE_TOO_LARGE_CODE: &str = "PAGE_TOO_LARGE";

/// The page did not fit in the request beside the others; it does alone.
pub const PAGES_TOO_LARGE_CODE: &str = "PAGES_TOO_LARGE";

/// The page cannot be read (a link, no permission, not UTF-8 text).
pub const PAGE_UNREADABLE_CODE: &str = "PAGE_UNREADABLE";

/// The page holds the tag that ends a file in an answer: given back, it
/// would be cut there.
pub const PAGE_HOLDS_TAG_CODE: &str = "PAGE_HOLDS_TAG";

/// The answer names a page by a name several of those sent have; `params`:
/// the name, the pages.
pub const PAGE_NAME_SHARED_CODE: &str = "PAGE_NAME_SHARED";

/// The answer gives a name that may mean a page the model was sent, but not
/// as the request spells it: a new version of it, or a new page; `params`:
/// the name, the page.
pub const PAGE_NAME_TAKEN_CODE: &str = "PAGE_NAME_TAKEN";

/// The page changed while the model answered.
pub const PAGE_CHANGED_CODE: &str = "PAGE_CHANGED";

/// The answer names a page of the project the model was not sent.
pub const PAGE_NOT_SENT_CODE: &str = "PAGE_NOT_SENT";

/// Why a run failed, as surfaced on `end.failureCategory`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureCategory {
    AgentError,
    RateLimit,
    Transient,
    Timeout,
    ToolLoop,
    SpawnFailed,
    /// The daemon restarted while the run was in flight.
    DaemonRestart,
    /// Contour was quit (or its daemon stopped) while the run was in
    /// flight: the run was stopped, on a `canceled` end (QA-114).
    AppQuit,
}

/// `start` payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunStartPayload {
    pub run_id: String,
    pub agent_id: String,
    pub bin: String,
    pub protocol_version: u32,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub reasoning: Option<String>,
    /// Whether this run continues a stored agent session.
    #[serde(default)]
    pub resumed: bool,
}

/// `end` payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunEndPayload {
    pub status: RunStatus,
    pub code: Option<i32>,
    #[serde(default)]
    pub signal: Option<String>,
    pub terminal_at: i64,
    #[serde(default)]
    pub artifact_paths: Vec<String>,
    #[serde(default)]
    pub resumable: bool,
    #[serde(default)]
    pub retryable: bool,
    #[serde(default)]
    pub failure_category: Option<FailureCategory>,
    #[serde(default)]
    pub error: Option<String>,
    /// The `code` and `params` of the [`RunErrorPayload`] it ended on, for
    /// the UI to word `error` in the user's language.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub error_params: Vec<String>,
}

/// `error` payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunErrorPayload {
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// What the text of `code` names (a file), in its order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub params: Vec<String>,
}

/// `stdout` / `stderr` payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunChunkPayload {
    pub chunk: String,
}

/// `run_retry_attempted` payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunRetryPayload {
    pub retry_attempt_index: u32,
    pub retry_max_attempts: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_category: Option<FailureCategory>,
    pub delay_ms: u64,
}

/// How a session is used (stored on conversations).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionMode {
    #[default]
    Design,
    Plan,
    Chat,
}

/// `POST /api/runs` body (`ChatRequest`, main fields).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatRequest {
    pub agent_id: String,
    /// What the agent gets as the user's request.
    pub message: String,
    /// What the chat shows and keeps as the user's message for a prepared
    /// turn (Save as skill, Finalize, Continue…): its short name, or the
    /// request itself. Present only on a prepared turn, which the store
    /// marks so a Retry after a reload sends `message` again, without the
    /// user's draft ([`Message::prepared_message`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shown_message: Option<String>,
    pub project_id: String,
    #[serde(default)]
    pub conversation_id: Option<String>,
    #[serde(default)]
    pub user_message_id: Option<String>,
    #[serde(default)]
    pub assistant_message_id: Option<String>,
    #[serde(default)]
    pub client_request_id: Option<String>,
    #[serde(default)]
    pub skill_id: Option<String>,
    #[serde(default)]
    pub skill_ids: Vec<String>,
    #[serde(default)]
    pub design_system_id: Option<String>,
    /// Project-relative paths the user attached.
    #[serde(default)]
    pub attachments: Vec<String>,
    /// Preview comments sent along as scoped context for this turn.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub comment_attachments: Vec<crate::CommentAttachment>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub reasoning: Option<String>,
    #[serde(default)]
    pub session_mode: Option<SessionMode>,
    #[serde(default)]
    pub locale: Option<String>,
    /// Bundled or user plugin applied to this run (spec 1.4: preset).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin_id: Option<String>,
    /// Answers to the plugin's `od.inputs`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin_inputs: Option<serde_json::Map<String, serde_json::Value>>,
    /// When the user sent this turn (epoch ms): for a queued message, when
    /// it was queued. Only a turn with it moves the project up Recent
    /// projects; scheduled runs leave it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent_at: Option<i64>,
}

/// `POST /api/runs` → 202.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateRunResponse {
    pub run_id: String,
    pub conversation_id: String,
    pub assistant_message_id: String,
    pub client_request_id: Option<String>,
    pub reused: bool,
    pub resumed: bool,
    /// The skills this turn's agent got, and why ([`Message::skills`]).
    /// Empty on a reused request.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<TurnSkill>,
}

/// Why a turn's agent got a skill.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillSource {
    /// The user picked it for this turn (an `@` chip, or `--skill`).
    Mention,
    /// The project's own skill, sent with every turn.
    Project,
    /// The plugin applied to the turn brings it.
    Plugin,
}

/// A skill asked for in one turn: what the agent got is the ones `found`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnSkill {
    pub id: String,
    pub source: SkillSource,
    /// False when no skill or design template has this id (deleted since):
    /// the agent did not get it.
    pub found: bool,
    /// What the id was found as; `None` when not found. Only a
    /// [`TurnSkillKind::Skill`] has a skill page (`/skills?skill=`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<TurnSkillKind>,
}

/// What a turn's skill id names: a skill, or a design template (a Remix
/// project's `skill_id`), which the agent gets as a skill too.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnSkillKind {
    Skill,
    DesignTemplate,
}

/// One run as listed by `GET /api/runs` and `GET /api/runs/:id`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunInfo {
    pub id: String,
    pub status: RunStatus,
    pub agent_id: String,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub conversation_id: Option<String>,
    #[serde(default)]
    pub assistant_message_id: Option<String>,
    #[serde(default)]
    pub client_request_id: Option<String>,
    pub created_at: i64,
    #[serde(default)]
    pub ended_at: Option<i64>,
    pub last_event_id: u64,
    /// The first line of the user's message the run answered, up to 200
    /// characters, kept with the run when it was created (chat runs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunsResponse {
    pub runs: Vec<RunInfo>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunResponse {
    pub run: RunInfo,
}

/// `POST /api/runs/:id/steer`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SteerRequest {
    pub message: String,
}

/// `POST /api/runs/:id/cancel` and `/steer` → 200/202.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunActionResponse {
    pub ok: bool,
    pub status: RunStatus,
}

/// One coding agent as reported by `GET /api/agents`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentInfo {
    pub id: String,
    pub name: String,
    pub bin: String,
    pub available: bool,
    /// Resolved executable, when found.
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    /// Flags found in `--help` that change how the agent is launched.
    #[serde(default)]
    pub capabilities: Vec<String>,
    pub supports_resume: bool,
    pub supports_steer: bool,
    #[serde(default)]
    pub error: Option<String>,
}

/// Agents earlier versions ran and this one does not (PR 5 of the cleanup,
/// Dec 2026), with the name they showed. A config, project, routine or run
/// may still name one: it is shown by this name and refused with
/// [`unknown_agent_message`], never swapped for another agent on disk.
pub const RETIRED_AGENTS: [(&str, &str); 11] = [
    ("deepseek-harness", "DeepSeek Harness"),
    ("deepseek", "DeepSeek TUI"),
    ("reasonix", "DeepSeek Reasonix"),
    ("trae-cli", "Trae CLI"),
    ("grok-build", "Grok Build"),
    ("codebuddy", "Codebuddy Code"),
    ("mimo", "MiMo Code"),
    ("atomcode", "AtomCode CLI"),
    ("vibe", "Mistral Vibe CLI"),
    ("kilo", "Kilo"),
    ("hermes", "Hermes"),
];

/// The name a retired agent showed, `None` for any other id.
#[must_use]
pub fn retired_agent_name(id: &str) -> Option<&'static str> {
    RETIRED_AGENTS
        .iter()
        .find(|(retired, _)| *retired == id)
        .map(|(_, name)| *name)
}

/// Why a run with an agent this build has no definition for is refused:
/// a retired agent says so by name, any other id is unknown.
#[must_use]
pub fn unknown_agent_message(id: &str) -> String {
    match retired_agent_name(id) {
        Some(name) => {
            format!("{name} is no longer supported. Pick another agent in Settings ▸ Agents.")
        }
        None => format!("unknown agent {id:?}"),
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentsResponse {
    pub agents: Vec<AgentInfo>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Conversation {
    pub id: String,
    pub project_id: String,
    pub title: Option<String>,
    pub session_mode: SessionMode,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConversationsResponse {
    pub conversations: Vec<Conversation>,
}

/// `POST /api/projects/:id/conversations`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateConversationRequest {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub session_mode: Option<SessionMode>,
    /// Fork: copy the messages of this conversation (same project)…
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed_from_conversation_id: Option<String>,
    /// …up to and including this message. Absent: copy all of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork_after_message_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConversationResponse {
    pub conversation: Conversation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageRole {
    User,
    Assistant,
    /// A keep turn's row (#602): the project put at a point of its turns
    /// ([`MessageKeep`]). Never sent to an agent; no agent wrote it.
    Keep,
}

/// What a keep turn's message records (#602): the point it put the project
/// at and what it did there, as the keep answered. Its run is the keep's
/// own (`keep-<uuid>`), undone and redone as any turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageKeep {
    /// The run of the turn the point is of.
    pub run_id: String,
    /// Before or after that turn.
    pub side: crate::TurnSide,
    /// Files the keep wrote, made or sent to the trash.
    pub written: usize,
    /// Files it left as they were (changed by hand, over 25 MB, no bytes).
    pub left: usize,
}

/// A stored message's stand-in for the text it shows: the next `bytes` of
/// the message's `content` ([`Message::events`]).
pub const STORED_TEXT_SPAN: &str = "text_span";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub id: String,
    pub conversation_id: String,
    pub role: MessageRole,
    pub content: String,
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub run_id: Option<String>,
    #[serde(default)]
    pub run_status: Option<RunStatus>,
    #[serde(default)]
    pub last_run_event_id: Option<u64>,
    pub position: i64,
    /// Persisted `agent` payloads of the run, in order. The text is in
    /// `content` once (#444): each run of `text_delta`s it holds is one
    /// `{"type": "text_span", "bytes": n}` ([`STORED_TEXT_SPAN`]), the next
    /// `n` bytes of `content`; text it does not hold stays a `text_delta`.
    #[serde(default)]
    pub events: Vec<Value>,
    #[serde(default)]
    pub attachments: Vec<String>,
    #[serde(default)]
    pub started_at: Option<i64>,
    #[serde(default)]
    pub ended_at: Option<i64>,
    pub created_at: i64,
    /// A user message of a prepared turn: what the agent got (`content` is
    /// what the chat shows). `None` for a message the user wrote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prepared_message: Option<String>,
    /// An assistant message: the skills its turn asked for, in the order the
    /// agent got them. Empty for a turn recorded before skills were kept.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<TurnSkill>,
    /// A keep turn's message ([`MessageRole::Keep`]): what it kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep: Option<MessageKeep>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MessagesResponse {
    pub messages: Vec<Message>,
}

/// `PUT /api/projects/:id/conversations/:cid/messages/:mid`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpsertMessageRequest {
    pub role: MessageRole,
    pub content: String,
    #[serde(default)]
    pub agent_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MessageResponse {
    pub message: Message,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn agent_event_wire_shape() {
        let ev = AgentEvent::ToolResult {
            tool_use_id: "t1".into(),
            content: "ok".into(),
            is_error: false,
        };
        assert_eq!(
            serde_json::to_value(&ev).unwrap_or_default(),
            json!({"type": "tool_result", "toolUseId": "t1", "content": "ok", "isError": false})
        );
        let back: AgentEvent =
            serde_json::from_value(json!({"type": "turn_end", "stopReason": "end_turn"}))
                .unwrap_or(AgentEvent::ThinkingStart);
        assert_eq!(
            back,
            AgentEvent::TurnEnd {
                stop_reason: "end_turn".into()
            }
        );
    }
}
