//! Chat transcript state: folds run frames into what an assistant turn shows
//! (text, thinking, tool rows, notices). Pure data, tested natively.

use crate::events::{AgentEvent, Message, RunFrame, RunStatus};
use od_contracts::CritiqueReport;
use serde_json::Value;

/// Longest tool input summary shown on a tool row.
const SUMMARY_CHARS: usize = 120;

/// Where an assistant turn stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnState {
    /// Request sent, no `start` yet.
    Pending,
    Running,
    Succeeded,
    Failed,
    Canceled,
}

impl TurnState {
    #[must_use]
    pub fn is_live(self) -> bool {
        matches!(self, Self::Pending | Self::Running)
    }
}

impl From<RunStatus> for TurnState {
    fn from(s: RunStatus) -> Self {
        match s {
            RunStatus::Running => Self::Running,
            RunStatus::Succeeded => Self::Succeeded,
            RunStatus::Failed => Self::Failed,
            RunStatus::Canceled => Self::Canceled,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    /// One-line description of the input (file path, command…).
    pub summary: String,
    /// Full file path of a write tool, as the agent sent it.
    pub path: Option<String>,
    /// `Some(is_error)` once the result arrived.
    pub result: Option<bool>,
    /// Files a folder row of "Files from this turn" stands for, or the
    /// count of a `+N more` row (`files` in the input).
    pub files: Option<u64>,
    /// Of a `+N more` row's files, those edited rather than new (`edited`
    /// in the input).
    pub edited: Option<u64>,
}

/// A file-writing call whose arguments still stream (`tool_in_flight`):
/// the agent is writing `path`, `bytes` so far. Live only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InFlight {
    pub id: String,
    pub name: String,
    pub path: String,
    pub bytes: u64,
}

impl ToolCall {
    /// Whether the row is one the engine adds when the turn ends, to list
    /// files changed outside the file tools (`od_runtime::turn_files`):
    /// it comes after the agent's last words and is no step of its work.
    #[must_use]
    pub fn is_turn_file_row(&self) -> bool {
        self.id.starts_with(TURN_FILE_ID) || self.name == MORE_FILES_TOOL
    }
}

/// Id prefix of the engine's end-of-turn file rows (`turn-file-1`…,
/// `turn-file-more`; `od_runtime::turn_files::report`).
const TURN_FILE_ID: &str = "turn-file";

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Text(String),
    Thinking(String),
    Tool(ToolCall),
    Error(String),
    /// A message the user pushed into the running turn (steer).
    Steered(String),
    /// The files the model was not sent, one line for each cause (#690).
    NotSent(Vec<String>),
}

impl Block {
    /// Whether the block has anything to show: Claude often streams a
    /// thinking block with no text, which would be a heading over nothing.
    #[must_use]
    pub fn shows(&self) -> bool {
        !matches!(self, Self::Thinking(text) if text.trim().is_empty())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TodoStatus {
    Pending,
    InProgress,
    Completed,
}

/// One step of the agent's plan (Claude's `TodoWrite`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Todo {
    pub content: String,
    /// Present-tense label shown while the step runs.
    pub active_form: String,
    pub status: TodoStatus,
}

/// Reads a `TodoWrite` input: `{"todos": [{content, status, activeForm}]}`.
#[must_use]
pub fn parse_todos(input: &Value) -> Option<Vec<Todo>> {
    let list = input.get("todos")?.as_array()?;
    Some(
        list.iter()
            .filter_map(|t| {
                let content = t.get("content")?.as_str()?.trim().to_owned();
                let status = match t.get("status").and_then(Value::as_str) {
                    Some("completed") => TodoStatus::Completed,
                    Some("in_progress") => TodoStatus::InProgress,
                    _ => TodoStatus::Pending,
                };
                let active_form = t
                    .get("activeForm")
                    .and_then(Value::as_str)
                    .map_or_else(|| content.clone(), |s| s.trim().to_owned());
                Some(Todo {
                    content,
                    active_form,
                    status,
                })
            })
            .collect(),
    )
}

/// "Step N/M" for the plan pill: N is the step in progress, else the next
/// one to start (M when all are done). `None` without a plan.
#[must_use]
pub fn plan_progress(todos: &[Todo]) -> Option<(usize, usize, &Todo)> {
    let total = todos.len();
    let last = todos.last()?;
    if let Some(i) = todos
        .iter()
        .position(|t| t.status == TodoStatus::InProgress)
    {
        return Some((i + 1, total, &todos[i]));
    }
    match todos.iter().position(|t| t.status != TodoStatus::Completed) {
        Some(i) => Some((i + 1, total, &todos[i])),
        None => Some((total, total, last)),
    }
}

/// The transcript once a conversation's stored messages arrive: the stored
/// ones, then what was added locally while they loaded (a message sent at
/// once). A local item wins over its stored copy (same id: the client names
/// the messages of a run), as it holds the live turn.
#[must_use]
pub fn merge_loaded<T>(stored: Vec<T>, local: Vec<T>, id: impl Fn(&T) -> &str) -> Vec<T> {
    let mut out: Vec<T> = stored
        .into_iter()
        .filter(|s| !local.iter().any(|l| id(l) == id(s)))
        .collect();
    out.extend(local);
    out
}

/// The composer after a chip, starter, example or toolbox action puts
/// `seed` in it: `seed` when it is empty, else what the user typed, kept,
/// and `seed` on a new line.
#[must_use]
pub fn seed_draft(draft: &str, seed: &str) -> String {
    let typed = draft.trim_end();
    if typed.trim().is_empty() {
        seed.to_owned()
    } else {
        format!("{typed}\n{seed}")
    }
}

/// Assistant prose as the user reads it: without the Design Jury protocol,
/// which the theater shows instead (`<CRITIQUE_RUN>` to its end, or to the
/// end of the text while it still streams), without the `<od-next>`
/// markers, which the chips under the turn show, and without the
/// `<artifact>` blocks, which become files (#663). The stored message keeps
/// them all.
#[must_use]
pub fn readable_prose<'a>(text: &'a str) -> std::borrow::Cow<'a, str> {
    use std::borrow::Cow;
    let then = |text: Cow<'a, str>, f: fn(&str) -> Cow<'_, str>| match text {
        Cow::Borrowed(t) => f(t),
        Cow::Owned(t) => Cow::Owned(f(&t).into_owned()),
    };
    // The blocks first: a page can hold the other markers as its own text.
    let text = then(text.into(), od_contracts::artifact::strip);
    let text = then(text, od_contracts::next_step::strip);
    then(text, without_jury_protocol)
}

fn without_jury_protocol(text: &str) -> std::borrow::Cow<'_, str> {
    const OPEN: &str = "<CRITIQUE_RUN";
    const CLOSE: &str = "</CRITIQUE_RUN>";
    let Some(start) = text.find(OPEN) else {
        return text.into();
    };
    let end = text[start..]
        .find(CLOSE)
        .map_or(text.len(), |i| start + i + CLOSE.len());
    format!("{}{}", &text[..start], &text[end..]).into()
}

/// One assistant turn, built from its run's frames.
#[derive(Debug, Clone, PartialEq)]
pub struct AssistantTurn {
    pub blocks: Vec<Block>,
    pub state: TurnState,
    pub run_id: Option<String>,
    pub model: Option<String>,
    /// Latest `status` label while running ("requesting", "thinking"…),
    /// until the agent puts out something newer (text, thinking, a tool
    /// call or its result): a stale label says nothing about now.
    pub status: Option<String>,
    /// The file the agent is writing right now, before its call is whole;
    /// gone once the call (or any newer output) arrives.
    pub in_flight: Option<InFlight>,
    /// The latest plan the agent wrote with `TodoWrite`.
    pub todos: Vec<Todo>,
    /// The run's project folder (from `start`), to make written paths
    /// project-relative.
    pub cwd: Option<String>,
    /// Latest Design Jury state, when the run had the jury on.
    pub critique: Option<CritiqueReport>,
    /// Media the agent generated during the run (track C2), in start order.
    pub media: Vec<od_contracts::MediaTask>,
    /// The agent's follow-up suggestions for this turn, from its keyed
    /// `<od-next>` markers (read by the daemon).
    pub suggestions: Vec<String>,
    /// Why the run failed, from its `end` (or its log, for a stored turn).
    pub failure: Option<od_contracts::FailureCategory>,
    /// When the run started (epoch ms), from the stored message: a run
    /// resumed after a reload keeps its clock.
    pub started_at: Option<i64>,
    /// When the run ended (epoch ms), from its `end` or the stored message:
    /// a finished turn's run time stays as it was.
    pub ended_at: Option<i64>,
    /// The skills the turn asked for (from the run's answer, or the stored
    /// message), in the order the agent got them.
    pub skills: Vec<od_contracts::TurnSkill>,
    /// A keep turn's row (#602): what it kept. No agent ran it: it has no
    /// blocks, and its run (`keep-<uuid>`) undoes it.
    pub keep: Option<od_contracts::MessageKeep>,
}

impl Default for AssistantTurn {
    fn default() -> Self {
        Self::new()
    }
}

impl AssistantTurn {
    #[must_use]
    pub fn new() -> Self {
        Self {
            blocks: Vec::new(),
            state: TurnState::Pending,
            run_id: None,
            model: None,
            status: None,
            in_flight: None,
            todos: Vec::new(),
            cwd: None,
            critique: None,
            media: Vec::new(),
            suggestions: Vec::new(),
            failure: None,
            started_at: None,
            ended_at: None,
            skills: Vec::new(),
            keep: None,
        }
    }

    /// Rebuilds a finished (or still running) turn from a stored message.
    #[must_use]
    pub fn from_stored(msg: &Message) -> Self {
        let mut turn = Self::new();
        turn.run_id.clone_from(&msg.run_id);
        turn.started_at = msg.started_at;
        turn.ended_at = msg.ended_at;
        if msg.role == od_contracts::MessageRole::Keep {
            // Its text is worded by the UI from `keep`, not its `content`.
            turn.keep.clone_from(&msg.keep);
            turn.state = TurnState::Succeeded;
            return turn;
        }
        turn.skills.clone_from(&msg.skills);
        // Where the next text span starts in `content` (#444).
        let mut at = 0usize;
        for raw in &msg.events {
            if raw.get("type").and_then(Value::as_str) == Some(od_contracts::STORED_TEXT_SPAN) {
                let len = raw
                    .get("bytes")
                    .and_then(Value::as_u64)
                    .and_then(|n| usize::try_from(n).ok())
                    .unwrap_or(0);
                if let Some(text) = at.checked_add(len).and_then(|end| msg.content.get(at..end)) {
                    turn.apply(RunFrame::Agent(AgentEvent::TextDelta {
                        delta: text.to_owned(),
                    }));
                }
                at = at.saturating_add(len);
                continue;
            }
            if let Ok(ev) = serde_json::from_value::<AgentEvent>(raw.clone()) {
                turn.apply(RunFrame::Agent(ev));
            }
        }
        let said = |b: &Block| !matches!(b, Block::NotSent(_));
        if !turn.blocks.iter().any(said) && !msg.content.is_empty() {
            turn.blocks.push(Block::Text(msg.content.clone()));
        }
        turn.state = msg.run_status.map_or(TurnState::Succeeded, TurnState::from);
        turn
    }

    /// Folds one frame into the turn.
    pub fn apply(&mut self, frame: RunFrame) {
        match frame {
            RunFrame::Start(start) => {
                self.state = TurnState::Running;
                self.run_id = Some(start.run_id);
                self.model = start.model;
                self.cwd = start.cwd;
            }
            RunFrame::Agent(ev) => self.apply_agent(ev),
            RunFrame::Error(message) => self.blocks.push(Block::Error(message)),
            RunFrame::AppClosed => {
                self.failure = Some(od_contracts::FailureCategory::DaemonRestart);
            }
            RunFrame::End(end) => {
                self.state = end.status.into();
                self.status = None;
                self.in_flight = None;
                self.failure = end.failure_category;
                self.ended_at = Some(end.terminal_at);
                if let Some(error) = crate::events::end_error(&end) {
                    self.push_error(error);
                }
            }
            RunFrame::Ignored => {}
        }
    }

    /// Adds an error block unless the same one is already shown.
    fn push_error(&mut self, error: String) {
        if !self
            .blocks
            .iter()
            .any(|b| matches!(b, Block::Error(m) if *m == error))
        {
            self.blocks.push(Block::Error(error));
        }
    }

    fn apply_agent(&mut self, ev: AgentEvent) {
        if self.state == TurnState::Pending {
            self.state = TurnState::Running;
        }
        if matches!(
            ev,
            AgentEvent::TextDelta { .. }
                | AgentEvent::ThinkingStart
                | AgentEvent::ThinkingDelta { .. }
                | AgentEvent::ToolUse { .. }
                | AgentEvent::ToolResult { .. }
        ) {
            self.status = None;
            self.in_flight = None;
        }
        match ev {
            AgentEvent::Status { label, model, .. } => {
                if !label.is_empty() {
                    self.status = Some(label);
                }
                if model.is_some() {
                    self.model = model;
                }
            }
            AgentEvent::TextDelta { delta } => match self.blocks.last_mut() {
                Some(Block::Text(text)) => text.push_str(&delta),
                _ => self.blocks.push(Block::Text(delta)),
            },
            AgentEvent::ThinkingStart => self.blocks.push(Block::Thinking(String::new())),
            AgentEvent::ThinkingDelta { delta } => match self.blocks.last_mut() {
                Some(Block::Thinking(text)) => text.push_str(&delta),
                _ => self.blocks.push(Block::Thinking(delta)),
            },
            AgentEvent::ToolUse { id, name, input } => {
                if name == PLAN_TOOL
                    && let Some(todos) = parse_todos(&input)
                {
                    self.todos = todos;
                }
                let summary = summarize_input(&name, &input);
                let path = is_write_tool(&name)
                    .then(|| {
                        ["file_path", "path"]
                            .iter()
                            .find_map(|k| input.get(*k)?.as_str())
                    })
                    .flatten()
                    .map(str::to_owned);
                let files = input.get("files").and_then(Value::as_u64);
                let edited = input.get("edited").and_then(Value::as_u64);
                self.blocks.push(Block::Tool(ToolCall {
                    id,
                    name,
                    summary,
                    path,
                    result: None,
                    files,
                    edited,
                }));
            }
            AgentEvent::ToolResult {
                tool_use_id,
                is_error,
                ..
            } => {
                let call = self.blocks.iter_mut().rev().find_map(|b| match b {
                    Block::Tool(c) if c.id == tool_use_id => Some(c),
                    _ => None,
                });
                if let Some(call) = call {
                    call.result = Some(is_error);
                }
            }
            AgentEvent::Error { code, .. }
                if code.as_deref() == Some(od_contracts::DAEMON_RESTART_CODE) =>
            {
                // The status line says it (UI-008): no error block.
                self.failure = Some(od_contracts::FailureCategory::DaemonRestart);
            }
            AgentEvent::Error { code, .. }
                if code.as_deref() == Some(od_contracts::APP_QUIT_CODE) =>
            {
                // Stopped by Contour quitting: the status line says it
                // (QA-114), no error block.
                self.failure = Some(od_contracts::FailureCategory::AppQuit);
            }
            AgentEvent::Error { message, .. } => self.blocks.push(Block::Error(message)),
            AgentEvent::ToolLoop {
                tool_name,
                count,
                stopped: true,
                ..
            } => self.blocks.push(Block::Error(crate::i18n::tf(
                crate::i18n::T::ToolLoopStopped,
                &[&tool_name, &count.to_string()],
            ))),
            AgentEvent::ToolInFlight {
                id,
                name,
                path,
                bytes,
            } => {
                self.status = None;
                self.in_flight = Some(InFlight {
                    id,
                    name,
                    path,
                    bytes,
                });
            }
            AgentEvent::FilesNotSent { files, more } => {
                self.blocks
                    .push(Block::NotSent(crate::events::not_sent_lines(&files, more)));
            }
            AgentEvent::Critique { report } => self.critique = Some(report),
            AgentEvent::NextSteps { suggestions } => self.suggestions = suggestions,
            AgentEvent::Media { task } => {
                match self.media.iter_mut().find(|m| m.task_id == task.task_id) {
                    Some(slot) => *slot = task,
                    None => self.media.push(task),
                }
            }
            // Usage, turn ends, raw lines, loop warnings: nothing to show.
            _ => {}
        }
    }

    /// The files the blocks of `text` name that this turn, now over, did
    /// not write: an answer cut or stopped, a page it may not replace, an
    /// agent whose blocks are no files. The chat hides the blocks, so it
    /// offers their content here (name, content). The daemon writes every
    /// block of an answer or none, each as a call `artifact-<n>`. A block
    /// that repeats a file the agent wrote with its own tool is left out.
    #[must_use]
    pub fn unsaved_files(&self, text: &str) -> Vec<(String, String)> {
        let written = |b: &Block| matches!(b, Block::Tool(c) if c.id.starts_with("artifact-"));
        if self.state.is_live() || self.blocks.iter().any(written) {
            return Vec::new();
        }
        let key =
            |path: &str| od_contracts::name_key(path.rsplit(['/', '\\']).next().unwrap_or(path));
        let own: Vec<String> = self
            .blocks
            .iter()
            .filter_map(|b| match b {
                Block::Tool(c) if c.result == Some(false) => c.path.as_deref().map(key),
                _ => None,
            })
            .collect();
        let found = od_contracts::artifact::blocks(text);
        let whole = found.whole.into_iter().map(|b| (b.file_name, b.content));
        let open = found
            .open
            .and_then(|o| Some((o.file_name?, o.content?..text.len())));
        whole
            .chain(open)
            .map(|(name, content)| (name, text[content].trim().to_owned()))
            .filter(|(name, content)| !content.is_empty() && !own.contains(&key(name)))
            .collect()
    }

    /// Whether the agent called a tool in this turn: it writes its files
    /// itself, so a block in its answer is code it shows, not a lost page.
    #[must_use]
    pub fn used_tools(&self) -> bool {
        self.blocks.iter().any(|b| matches!(b, Block::Tool(_)))
    }

    /// All assistant prose, concatenated (for question forms and copy).
    #[must_use]
    pub fn text(&self) -> String {
        self.blocks
            .iter()
            .filter_map(|b| match b {
                Block::Text(t) => Some(t.as_str()),
                _ => None,
            })
            .collect()
    }

    /// Project files (relative paths) the agent wrote or edited in this
    /// turn. Built from the full tool paths and the run's cwd, never from
    /// the truncated row summary; writes outside the project are left out.
    #[must_use]
    pub fn touched_files(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for b in &self.blocks {
            let Block::Tool(c) = b else { continue };
            if !is_write_tool(&c.name) {
                continue;
            }
            let Some(rel) = c
                .path
                .as_deref()
                .and_then(|p| project_relative(p, self.cwd.as_deref()))
            else {
                continue;
            };
            if !out.contains(&rel) {
                out.push(rel);
            }
        }
        out
    }

    /// Files this turn wrote or edited, project-relative, in first-touch
    /// order. A file written and then edited counts as written.
    #[must_use]
    pub fn file_ops(&self) -> Vec<(String, FileOp)> {
        let mut out: Vec<(String, FileOp)> = Vec::new();
        for b in &self.blocks {
            let Block::Tool(c) = b else { continue };
            let op = match c.name.as_str() {
                "Write" | "write_file" => FileOp::Write,
                "Edit" | "MultiEdit" | "edit_file" => FileOp::Edit,
                _ => continue,
            };
            let Some(rel) = c
                .path
                .as_deref()
                .and_then(|p| project_relative(p, self.cwd.as_deref()))
            else {
                continue;
            };
            if !out.iter().any(|(p, _)| *p == rel) {
                out.push((rel, op));
            }
        }
        out
    }

    /// Files the folder row `rel` (`frames/`) of [`Self::file_ops`] stands
    /// for; `None` for a file.
    #[must_use]
    pub fn folder_files(&self, rel: &str) -> Option<u64> {
        self.blocks.iter().find_map(|b| match b {
            Block::Tool(c)
                if c.files.is_some()
                    && c.path
                        .as_deref()
                        .and_then(|p| project_relative(p, self.cwd.as_deref()))
                        .as_deref()
                        == Some(rel) =>
            {
                c.files
            }
            _ => None,
        })
    }

    /// Files the row `rel` of [`Self::file_ops`] stands for: a folder
    /// row's count (`frames/ (1000 files)` is 1000), 1 for a file.
    #[must_use]
    pub fn row_files(&self, rel: &str) -> u64 {
        self.folder_files(rel).unwrap_or(1)
    }

    /// Files the turn wrote or edited, counting each file a folder row
    /// stands for and the unlisted ones, never rows.
    #[must_use]
    pub fn files_count(&self) -> u64 {
        let listed: u64 = self.touched_files().iter().map(|r| self.row_files(r)).sum();
        listed + self.unlisted_files()
    }

    /// Files changed outside the file tools that the turn did not list
    /// (the `+N more` row the engine adds past its row limit).
    #[must_use]
    pub fn unlisted_files(&self) -> u64 {
        self.blocks
            .iter()
            .filter_map(|b| match b {
                Block::Tool(c) if c.name == MORE_FILES_TOOL => c.files,
                _ => None,
            })
            .sum()
    }

    /// Of [`Self::unlisted_files`], the files edited rather than new.
    #[must_use]
    pub fn unlisted_edited(&self) -> u64 {
        self.blocks
            .iter()
            .filter_map(|b| match b {
                Block::Tool(c) if c.name == MORE_FILES_TOOL => c.edited,
                _ => None,
            })
            .sum()
    }
}

/// One entry of a turn's process, in the order the agent did it.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    /// The agent's plan, where it first wrote it. It shows the plan as it
    /// stands now; later plan updates add no entry of their own.
    Plan,
    /// Thinking, a tool call, the words between them, or a steer.
    Block(Block),
}

impl Step {
    /// Whether the entry is work the agent did (plan, thinking, a tool
    /// call), not words between the steps or a message pushed in.
    #[must_use]
    pub fn is_work(&self) -> bool {
        matches!(
            self,
            Self::Plan | Self::Block(Block::Thinking(_) | Block::Tool(_))
        )
    }
}

/// An assistant turn as the transcript lays it out: the agent's opening
/// words, its process (planning and execution as one task, from the first
/// step to the last), then the reply. Errors always go with the reply,
/// where they are seen even with the process folded.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TurnLayout {
    pub intro: Vec<Block>,
    pub process: Vec<Step>,
    pub reply: Vec<Block>,
}

impl TurnLayout {
    /// Work steps in the process (see [`Step::is_work`]).
    #[must_use]
    pub fn steps(&self) -> usize {
        self.process.iter().filter(|s| s.is_work()).count()
    }
}

impl AssistantTurn {
    /// Splits the turn into opening words, process and reply. The process
    /// keeps the order the agent worked in; the plan sits where the agent
    /// first wrote it (`TodoWrite`).
    #[must_use]
    pub fn layout(&self) -> TurnLayout {
        let is_step = |b: &Block| match b {
            Block::Thinking(_) => b.shows(),
            Block::Tool(c) => !c.is_turn_file_row(),
            _ => false,
        };
        let (Some(first), Some(last)) = (
            self.blocks.iter().position(is_step),
            self.blocks.iter().rposition(is_step),
        ) else {
            return TurnLayout {
                reply: self.blocks.clone(),
                ..TurnLayout::default()
            };
        };
        let has_plan = !self.todos.is_empty();
        let mut layout = TurnLayout {
            intro: self.blocks[..first].to_vec(),
            ..TurnLayout::default()
        };
        let mut planned = false;
        for b in &self.blocks[first..=last] {
            match b {
                Block::Error(_) => layout.reply.push(b.clone()),
                Block::Tool(c) if c.is_turn_file_row() => layout.reply.push(b.clone()),
                Block::Tool(c) if has_plan && c.name == PLAN_TOOL => {
                    if !planned {
                        planned = true;
                        layout.process.push(Step::Plan);
                    }
                }
                _ if !b.shows() => {}
                _ => layout.process.push(Step::Block(b.clone())),
            }
        }
        layout.reply.extend(self.blocks[last + 1..].iter().cloned());
        layout
    }

    /// Whether the turn's process shows open: while the run goes on, when
    /// it did not succeed, and while its plan has steps left (so the reader
    /// sees what "Continue remaining tasks" would send).
    #[must_use]
    pub fn process_open(&self) -> bool {
        self.state != TurnState::Succeeded
            || self.todos.iter().any(|t| t.status != TodoStatus::Completed)
    }
}

/// How long a turn's run took, in ms: up to `now` while it runs, frozen at
/// its end once over. The run's stored clock (`started_at`, `ended_at`)
/// wins; `seen` is when this window saw the run start and stop, for a run
/// sent from here (no stored start yet). `None` when the start is unknown,
/// or the end of a finished run is.
#[must_use]
pub fn run_time_ms(
    turn: &AssistantTurn,
    seen: (Option<i64>, Option<i64>),
    now: i64,
) -> Option<i64> {
    let (start, end) = match turn.started_at {
        Some(start) => (start, turn.ended_at.or(seen.1)),
        None => (seen.0?, seen.1),
    };
    let end = if turn.state.is_live() { now } else { end? };
    Some((end - start).max(0))
}

/// Tool name of Claude's plan updates, shown as the turn's Plan list.
pub const PLAN_TOOL: &str = "TodoWrite";

/// Tool name of the engine's `+N more` row (`od_runtime::turn_files::MORE_TOOL`).
pub const MORE_FILES_TOOL: &str = "TurnFilesMore";

/// How a turn touched a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileOp {
    Write,
    Edit,
}

fn is_write_tool(name: &str) -> bool {
    matches!(
        name,
        "Write" | "Edit" | "MultiEdit" | "write_file" | "edit_file"
    )
}

/// Picks the most telling field of a tool input for a one-line row.
#[must_use]
pub fn summarize_input(name: &str, input: &Value) -> String {
    const KEYS: [&str; 7] = [
        "file_path",
        "path",
        "command",
        "pattern",
        "url",
        "query",
        "description",
    ];
    let pick = KEYS
        .iter()
        .find_map(|k| input.get(*k).and_then(Value::as_str))
        .map(str::to_owned)
        .or_else(|| match input {
            Value::String(s) => Some(s.clone()),
            _ => None,
        })
        .unwrap_or_default();
    let line = pick.lines().next().unwrap_or_default().trim();
    let line = if is_write_tool(name) {
        strip_cwd(line)
    } else {
        line
    };
    truncate(line, SUMMARY_CHARS)
}

/// `path` relative to the project folder `cwd`; `None` when it lies outside.
/// Without a cwd (a stored turn) only the `…/projects/<id>/` layout is known.
fn project_relative(path: &str, cwd: Option<&str>) -> Option<String> {
    // Windows paths (`C:\p\a.mp4`) compare as `C:/p/a.mp4`.
    let path = path.trim().replace('\\', "/");
    let cwd = cwd.map(|c| c.replace('\\', "/"));
    let path = path.as_str();
    let cwd = cwd.as_deref();
    let is_drive = |p: &str| {
        let b = p.as_bytes();
        b.len() > 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'/'
    };
    let rel = if path.starts_with('/') || is_drive(path) {
        match cwd.map(|c| c.trim_end_matches('/')) {
            Some(cwd) => {
                // macOS: the daemon may name `/var/…` while the agent
                // reports the real `/private/var/…` (or the other way round).
                let other = cwd
                    .strip_prefix("/private")
                    .map_or_else(|| format!("/private{cwd}"), str::to_owned);
                [cwd, other.as_str()]
                    .iter()
                    .find_map(|root| path.strip_prefix(root)?.strip_prefix('/'))?
            }
            None => {
                let rel = strip_cwd(path);
                (rel != path).then_some(rel)?
            }
        }
    } else {
        path
    };
    let rel = rel.trim_start_matches("./");
    (!rel.is_empty()).then(|| rel.to_owned())
}

/// Agents report absolute paths; the project-relative tail is what matters.
fn strip_cwd(path: &str) -> &str {
    path.rsplit_once("/projects/")
        .and_then(|(_, rest)| rest.split_once('/').map(|(_, rel)| rel))
        .unwrap_or(path)
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_owned();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::decode_frame;
    use serde_json::json;

    fn agent(v: Value) -> RunFrame {
        decode_frame("agent", &v.to_string())
    }

    /// The files the model was not sent show live and in a stored turn, one
    /// line for each cause, before the answer (#690).
    #[test]
    fn the_files_not_sent_are_named_with_their_cause() {
        use crate::i18n::{T, tf};
        let event = serde_json::json!({"type": "files_not_sent", "more": 3, "files": [
            {"path": "a.png", "reason": "not_text"},
            {"path": "b.txt", "reason": "too_large"},
            {"path": "c.pdf", "reason": "not_text"},
        ]});
        let mut live = AssistantTurn::default();
        live.apply(RunFrame::Agent(
            serde_json::from_value(event.clone()).unwrap(),
        ));
        let [Block::NotSent(lines)] = &live.blocks[..] else {
            panic!("{:?}", live.blocks);
        };
        assert_eq!(
            lines[..],
            [
                tf(T::FilesNotText, &["a.png, c.pdf"]),
                tf(T::FilesTooLarge, &["b.txt +3"]),
            ]
        );
        // A stored turn whose text has no event of its own still shows it.
        let stored: Message = serde_json::from_value(serde_json::json!({
            "id": "m", "conversationId": "c", "role": "assistant", "content": "Done.",
            "events": [event], "position": 1, "createdAt": 1,
        }))
        .unwrap();
        let turn = AssistantTurn::from_stored(&stored);
        assert_eq!(turn.blocks[0], live.blocks[0]);
        assert_eq!(turn.blocks[1], Block::Text("Done.".into()));
    }

    #[test]
    fn windows_paths_are_project_relative() {
        assert_eq!(
            project_relative("C:\\p\\renders\\clip.mp4", Some("C:\\p")).as_deref(),
            Some("renders/clip.mp4")
        );
        assert_eq!(project_relative("D:\\other\\x.mp4", Some("C:\\p")), None);
        assert_eq!(
            project_relative("/u/p/a/b.html", Some("/u/p")).as_deref(),
            Some("a/b.html")
        );
    }

    #[test]
    fn a_message_sent_while_the_transcript_loads_is_kept() {
        fn id<'a>(s: &'a (&str, &str)) -> &'a str {
            s.0
        }
        // Nothing sent meanwhile: the stored transcript as is.
        let stored = vec![("u1", "stored"), ("a1", "stored")];
        assert_eq!(merge_loaded(stored.clone(), vec![], id), stored);
        // Sent meanwhile, not stored yet: kept after the stored ones.
        let local = vec![("u2", "local"), ("a2", "local")];
        assert_eq!(
            merge_loaded(stored.clone(), local.clone(), id),
            vec![
                ("u1", "stored"),
                ("a1", "stored"),
                ("u2", "local"),
                ("a2", "local")
            ]
        );
        // Already stored too: once, the local (live) copy.
        let both = vec![("u2", "stored"), ("a2", "stored")];
        assert_eq!(merge_loaded(both, local.clone(), id), local);
    }

    #[test]
    fn text_deltas_merge_and_tools_split_them() {
        let mut t = AssistantTurn::new();
        t.apply(decode_frame(
            "start",
            r#"{"runId":"r1","agentId":"claude","bin":"claude","protocolVersion":1,"model":"m"}"#,
        ));
        assert_eq!(t.state, TurnState::Running);
        t.apply(agent(json!({"type": "text_delta", "delta": "Hel"})));
        t.apply(agent(json!({"type": "text_delta", "delta": "lo"})));
        t.apply(agent(
            json!({"type": "tool_use", "id": "t1", "name": "Write",
            "input": {"file_path": "/data/projects/p1/index.html", "content": "<h1>"}}),
        ));
        t.apply(agent(
            json!({"type": "tool_result", "toolUseId": "t1", "content": "ok", "isError": false}),
        ));
        t.apply(agent(json!({"type": "text_delta", "delta": " done"})));
        assert_eq!(
            t.blocks,
            vec![
                Block::Text("Hello".into()),
                Block::Tool(ToolCall {
                    id: "t1".into(),
                    name: "Write".into(),
                    summary: "index.html".into(),
                    path: Some("/data/projects/p1/index.html".into()),
                    result: Some(false),
                    files: None,
                    edited: None,
                }),
                Block::Text(" done".into()),
            ]
        );
        assert_eq!(t.text(), "Hello done");
        assert_eq!(t.touched_files(), vec!["index.html".to_owned()]);
    }

    #[test]
    fn folder_rows_and_the_more_row_carry_their_counts() {
        let mut t = AssistantTurn::new();
        t.apply(decode_frame(
            "start",
            r#"{"runId":"r1","agentId":"claude","bin":"claude","protocolVersion":1,"cwd":"/p"}"#,
        ));
        t.apply(agent(
            json!({"type": "tool_use", "id": "a", "name": "Write",
            "input": {"file_path": "/p/frames/", "files": 1000}}),
        ));
        t.apply(agent(
            json!({"type": "tool_use", "id": "b", "name": "Write",
            "input": {"file_path": "/p/clip.mp4"}}),
        ));
        t.apply(agent(
            json!({"type": "tool_use", "id": "c", "name": MORE_FILES_TOOL,
            "input": {"files": 70, "description": "+70 more"}}),
        ));
        assert_eq!(
            t.file_ops(),
            [
                ("frames/".to_owned(), FileOp::Write),
                ("clip.mp4".to_owned(), FileOp::Write)
            ]
        );
        assert_eq!(t.folder_files("frames/"), Some(1000));
        assert_eq!(t.folder_files("clip.mp4"), None);
        assert_eq!(t.unlisted_files(), 70);
        assert_eq!(t.row_files("frames/"), 1000);
        assert_eq!(t.row_files("clip.mp4"), 1);
        assert_eq!(t.files_count(), 1071, "files, not the 2 rows");
        // A row without `edited` (a run from before QA-036) edits none.
        assert_eq!(t.unlisted_edited(), 0);
    }

    #[test]
    fn the_more_row_says_how_many_of_its_files_were_edited() {
        let mut t = AssistantTurn::new();
        t.apply(agent(
            json!({"type": "tool_use", "id": "turn-file-more", "name": MORE_FILES_TOOL,
            "input": {"files": 10, "edited": 6, "description": "+10 more"}}),
        ));
        assert_eq!(t.unlisted_files(), 10);
        assert_eq!(t.unlisted_edited(), 6);
    }

    #[test]
    fn touched_files_are_relative_to_the_run_cwd_and_never_truncated() {
        let write = |path: &str| {
            agent(json!({"type": "tool_use", "id": path, "name": "Write",
                "input": {"file_path": path, "content": "x"}}))
        };
        let start = |cwd: &str| {
            decode_frame(
                "start",
                &json!({"runId": "r", "agentId": "claude", "bin": "claude",
                    "protocolVersion": 1, "cwd": cwd})
                .to_string(),
            )
        };
        let long = format!("{}/index.html", "a".repeat(130));
        let mut t = AssistantTurn::new();
        t.apply(start("/Users/me/projects/site"));
        t.apply(write("/Users/me/projects/site/pages/about.html"));
        t.apply(write(&format!("/Users/me/projects/site/{long}")));
        t.apply(write("notes/plan.md"));
        t.apply(write("/Users/me/.zshrc"));
        assert_eq!(
            t.touched_files(),
            vec![
                "pages/about.html".to_owned(),
                long,
                "notes/plan.md".to_owned()
            ]
        );

        let mut t = AssistantTurn::new();
        t.apply(start("/Users/me/site"));
        t.apply(write("/Users/me/site/index.html"));
        assert_eq!(t.touched_files(), vec!["index.html".to_owned()]);

        let mut t = AssistantTurn::new();
        t.apply(start("/var/folders/x/projects/p1"));
        t.apply(write("/private/var/folders/x/projects/p1/index.html"));
        t.apply(write("/var/folders/x/projects/p1/a.html"));
        assert_eq!(
            t.touched_files(),
            vec!["index.html".to_owned(), "a.html".to_owned()]
        );
    }

    #[test]
    fn todo_write_drives_the_plan_pill() {
        let mut t = AssistantTurn::new();
        assert!(plan_progress(&t.todos).is_none());
        let plan = |a: &str, b: &str, c: &str| {
            agent(
                json!({"type": "tool_use", "id": "p", "name": "TodoWrite", "input": {"todos": [
                    {"content": "Sketch layout", "activeForm": "Sketching layout", "status": a},
                    {"content": "Write HTML", "activeForm": "Writing HTML", "status": b},
                    {"content": "Polish", "status": c}
                ]}}),
            )
        };
        t.apply(plan("in_progress", "pending", "pending"));
        let (n, m, step) = plan_progress(&t.todos).unwrap_or_else(|| panic!("plan"));
        assert_eq!(
            (n, m, step.active_form.as_str()),
            (1, 3, "Sketching layout")
        );
        t.apply(plan("completed", "completed", "pending"));
        let (n, _, step) = plan_progress(&t.todos).unwrap_or_else(|| panic!("plan"));
        assert_eq!(
            (n, step.active_form.as_str()),
            (3, "Polish"),
            "next step to start"
        );
        t.apply(plan("completed", "completed", "completed"));
        assert_eq!(plan_progress(&t.todos).map(|p| (p.0, p.1)), Some((3, 3)));
        assert!(parse_todos(&json!({"todos": "x"})).is_none());
    }

    fn tool(id: &str, name: &str, input: Value) -> RunFrame {
        agent(json!({"type": "tool_use", "id": id, "name": name, "input": input}))
    }

    fn text(delta: &str) -> RunFrame {
        agent(json!({"type": "text_delta", "delta": delta}))
    }

    fn plan_input(status: &str) -> Value {
        json!({"todos": [{"content": "Write the page", "status": status}]})
    }

    fn names(steps: &[Step]) -> Vec<String> {
        steps
            .iter()
            .map(|s| match s {
                Step::Plan => "plan".to_owned(),
                Step::Block(Block::Tool(c)) => format!("tool:{}", c.id),
                Step::Block(Block::Thinking(t)) => format!("thinking:{t}"),
                Step::Block(Block::Text(t)) => format!("text:{t}"),
                Step::Block(other) => format!("{other:?}"),
            })
            .collect()
    }

    #[test]
    fn the_process_keeps_the_order_the_agent_worked_in() {
        let mut t = AssistantTurn::new();
        t.apply(text("Let me look."));
        t.apply(agent(json!({"type": "thinking_start"})));
        t.apply(agent(
            json!({"type": "thinking_delta", "delta": "hero first"}),
        ));
        t.apply(tool("p1", PLAN_TOOL, plan_input("in_progress")));
        t.apply(tool("read", "Read", json!({"file_path": "/p/brief.md"})));
        t.apply(text("Now the page."));
        t.apply(tool(
            "write",
            "Write",
            json!({"file_path": "/p/index.html"}),
        ));
        t.apply(RunFrame::Error("disk is slow".into()));
        t.apply(tool("p2", PLAN_TOOL, plan_input("completed")));
        t.apply(tool("bash", "Bash", json!({"command": "ls"})));
        t.apply(text("Done: index.html."));
        let l = t.layout();
        assert_eq!(l.intro, [Block::Text("Let me look.".into())]);
        assert_eq!(
            names(&l.process),
            [
                "thinking:hero first",
                "plan",
                "tool:read",
                "text:Now the page.",
                "tool:write",
                "tool:bash"
            ],
            "the plan sits where it was first written, later updates add nothing"
        );
        assert_eq!(
            l.reply,
            [
                Block::Error("disk is slow".into()),
                Block::Text("Done: index.html.".into())
            ],
            "errors and the reply stay outside the process"
        );
        assert_eq!(l.steps(), 5, "thinking, plan, three tools; not the words");
        assert_eq!(t.todos[0].status, TodoStatus::Completed, "the latest plan");
    }

    #[test]
    fn the_reply_stays_outside_when_the_engine_lists_files_after_it() {
        // A file made by a command (no file tool): when the turn ends, the
        // engine adds its own rows after the agent's last words.
        let mut t = AssistantTurn::new();
        t.apply(tool("bash", "Bash", json!({"command": "python gen.py"})));
        t.apply(text("Done: the image is out.png."));
        t.apply(tool(
            "turn-file-1",
            "Write",
            json!({"file_path": "/p/out.png"}),
        ));
        t.apply(tool(
            "turn-file-more",
            MORE_FILES_TOOL,
            json!({"files": 3, "description": "+3 more"}),
        ));
        let l = t.layout();
        assert_eq!(names(&l.process), ["tool:bash"]);
        assert_eq!(l.steps(), 1, "the engine's rows are no steps");
        assert_eq!(
            l.reply.first(),
            Some(&Block::Text("Done: the image is out.png.".into())),
            "{:?}",
            l.reply
        );
        assert_eq!(l.reply.len(), 3, "the engine's rows follow the reply");
        // Should one land between steps, it still goes with the reply.
        let mut t = AssistantTurn::new();
        t.apply(tool("bash", "Bash", json!({"command": "make"})));
        t.apply(tool(
            "turn-file-1",
            "Write",
            json!({"file_path": "/p/a.png"}),
        ));
        t.apply(tool("read", "Read", json!({"file_path": "/p/a.png"})));
        let l = t.layout();
        assert_eq!(names(&l.process), ["tool:bash", "tool:read"]);
        assert!(
            matches!(l.reply.as_slice(), [Block::Tool(c)] if c.id == "turn-file-1"),
            "{:?}",
            l.reply
        );
        // A turn with only the engine's rows has no process at all.
        let mut t = AssistantTurn::new();
        t.apply(text("Rendered."));
        t.apply(tool(
            "turn-file-1",
            "Write",
            json!({"file_path": "/p/a.mp4"}),
        ));
        assert!(t.layout().process.is_empty());
    }

    #[test]
    fn the_process_stays_open_while_the_plan_has_work_left() {
        let mut t = AssistantTurn::new();
        t.apply(tool("p", PLAN_TOOL, plan_input("in_progress")));
        assert!(t.process_open(), "running");
        t.state = TurnState::Succeeded;
        assert!(t.process_open(), "succeeded, but a step is left");
        t.apply(tool("p2", PLAN_TOOL, plan_input("completed")));
        assert!(!t.process_open(), "succeeded with the plan done");
        t.state = TurnState::Canceled;
        assert!(t.process_open(), "stopped");
        let done = AssistantTurn {
            state: TurnState::Succeeded,
            ..AssistantTurn::new()
        };
        assert!(!done.process_open(), "succeeded without a plan");
    }

    #[test]
    fn a_turn_without_steps_is_all_reply() {
        let mut t = AssistantTurn::new();
        t.apply(text("Just an answer."));
        t.apply(agent(json!({"type": "thinking_start"})));
        let l = t.layout();
        assert!(l.process.is_empty() && l.intro.is_empty(), "{l:?}");
        assert_eq!(l.reply.len(), 2);
        assert_eq!(l.steps(), 0);
        assert_eq!(AssistantTurn::new().layout(), TurnLayout::default());
    }

    #[test]
    fn a_plan_update_that_reads_as_no_plan_stays_a_tool_row() {
        let mut t = AssistantTurn::new();
        t.apply(tool("p", PLAN_TOOL, json!({"todos": "x"})));
        assert_eq!(names(&t.layout().process), ["tool:p"]);
        let mut t = AssistantTurn::new();
        t.apply(tool("p", PLAN_TOOL, plan_input("pending")));
        assert_eq!(names(&t.layout().process), ["plan"]);
    }

    #[test]
    fn run_time_ticks_while_live_and_freezes_at_the_end() {
        let turn = |state, started_at, ended_at| AssistantTurn {
            state,
            started_at,
            ended_at,
            ..AssistantTurn::new()
        };
        let none = (None, None);
        // Stored clock: live counts up to now, finished stays put.
        let live = turn(TurnState::Running, Some(1_000), None);
        assert_eq!(run_time_ms(&live, none, 4_000), Some(3_000));
        assert_eq!(run_time_ms(&live, none, 9_000), Some(8_000));
        let done = turn(TurnState::Succeeded, Some(1_000), Some(61_000));
        assert_eq!(run_time_ms(&done, none, 4_000), Some(60_000));
        assert_eq!(run_time_ms(&done, none, 999_999), Some(60_000), "frozen");
        // Sent from this window: what the window saw.
        let here = turn(TurnState::Running, None, None);
        assert_eq!(run_time_ms(&here, (Some(500), None), 2_500), Some(2_000));
        let here_done = turn(TurnState::Failed, None, Some(99_000));
        assert_eq!(
            run_time_ms(&here_done, (Some(500), Some(7_500)), 50_000),
            Some(7_000),
            "the window's own clock, not the daemon's end against it"
        );
        // Unknown start, or a finished run with no known end: no time.
        assert_eq!(run_time_ms(&here, none, 2_500), None);
        let no_end = turn(TurnState::Succeeded, Some(1_000), None);
        assert_eq!(run_time_ms(&no_end, none, 2_500), None);
        // A stored end before its start (clock skew) is no negative time.
        let skew = turn(TurnState::Canceled, Some(5_000), Some(4_000));
        assert_eq!(run_time_ms(&skew, none, 0), Some(0));
    }

    #[test]
    fn the_run_end_and_a_stored_message_carry_the_end_time() {
        let mut t = AssistantTurn::new();
        t.apply(decode_frame(
            "end",
            r#"{"status":"succeeded","code":0,"terminalAt":4242}"#,
        ));
        assert_eq!(t.ended_at, Some(4242));
        let msg: Message = serde_json::from_value(json!({
            "id": "m", "conversationId": "c", "role": "assistant", "content": "x",
            "position": 1, "createdAt": 1, "startedAt": 1000, "endedAt": 5000
        }))
        .unwrap_or_else(|e| panic!("{e}"));
        let t = AssistantTurn::from_stored(&msg);
        assert_eq!(
            run_time_ms(&t, (None, None), 0),
            Some(4000),
            "a reloaded turn keeps its run time"
        );
    }

    #[test]
    fn empty_thinking_blocks_do_not_show() {
        assert!(!Block::Thinking(String::new()).shows());
        assert!(!Block::Thinking(" \n ".into()).shows());
        assert!(Block::Thinking("why".into()).shows());
        assert!(Block::Text(String::new()).shows());
    }

    fn in_flight(id: &str, path: &str, bytes: u64) -> RunFrame {
        agent(
            json!({"type": "tool_in_flight", "id": id, "name": "Write", "path": path, "bytes": bytes}),
        )
    }

    #[test]
    fn a_file_being_written_shows_until_its_call_or_newer_output() {
        let mut t = AssistantTurn::new();
        t.apply(agent(json!({"type": "thinking_start"})));
        t.apply(agent(json!({"type": "status", "label": "thinking"})));
        t.apply(in_flight("w", "/p/index.html", 180));
        assert_eq!(t.status, None, "the write is newer than the label");
        t.apply(in_flight("w", "/p/index.html", 2048));
        assert_eq!(
            t.in_flight,
            Some(InFlight {
                id: "w".into(),
                name: "Write".into(),
                path: "/p/index.html".into(),
                bytes: 2048,
            })
        );
        // No block of its own: the call's row comes with its `tool_use`.
        assert_eq!(t.blocks.len(), 1);
        t.apply(agent(
            json!({"type": "tool_use", "id": "w", "name": "Write",
            "input": {"file_path": "/p/index.html", "content": "x"}}),
        ));
        assert_eq!(t.in_flight, None);
        for newer in [
            json!({"type": "text_delta", "delta": "Done"}),
            json!({"type": "thinking_start"}),
            json!({"type": "thinking_delta", "delta": "hm"}),
            json!({"type": "tool_result", "toolUseId": "w", "content": "ok", "isError": false}),
        ] {
            t.apply(in_flight("v", "/p/b.html", 10));
            t.apply(agent(newer.clone()));
            assert_eq!(t.in_flight, None, "{newer}");
        }
        t.apply(in_flight("v", "/p/b.html", 10));
        t.apply(decode_frame(
            "end",
            r#"{"status":"canceled","code":null,"terminalAt":1}"#,
        ));
        assert_eq!(t.in_flight, None, "a stopped run writes nothing more");
    }

    #[test]
    fn a_status_label_lasts_until_newer_output() {
        let mut t = AssistantTurn::new();
        t.apply(agent(json!({"type": "status", "label": "requesting"})));
        assert_eq!(t.status.as_deref(), Some("requesting"));
        t.apply(agent(json!({"type": "text_delta", "delta": "Hi"})));
        assert_eq!(t.status, None, "text came after the label");
        t.apply(agent(json!({"type": "status", "label": "thinking"})));
        t.apply(agent(
            json!({"type": "tool_use", "id": "t", "name": "Bash", "input": {"command": "ls"}}),
        ));
        assert_eq!(t.status, None, "a tool call came after the label");
    }

    #[test]
    fn thinking_blocks_collect_deltas() {
        let mut t = AssistantTurn::new();
        t.apply(agent(json!({"type": "thinking_start"})));
        t.apply(agent(json!({"type": "thinking_delta", "delta": "a"})));
        t.apply(agent(json!({"type": "thinking_delta", "delta": "b"})));
        assert_eq!(t.blocks, vec![Block::Thinking("ab".into())]);
        assert_eq!(
            t.state,
            TurnState::Running,
            "first agent event implies running"
        );
    }

    #[test]
    fn a_turn_cut_short_by_contour_closing_says_so_in_plain_words() {
        // QA-030: what the restarted daemon replays for a run it found running.
        let mut t = AssistantTurn::new();
        t.apply(decode_frame(
            "error",
            r#"{"message":"the daemon restarted while this run was in progress","code":"DAEMON_RESTART"}"#,
        ));
        t.apply(decode_frame(
            "end",
            r#"{"status":"failed","code":null,"terminalAt":1,"retryable":true,"failureCategory":"daemon_restart","error":"daemon restarted"}"#,
        ));
        assert_eq!(t.state, TurnState::Failed);
        assert_eq!(
            t.failure,
            Some(od_contracts::FailureCategory::DaemonRestart)
        );
        // UI-008: one message, the status line's; no error block beside it.
        assert!(
            !t.blocks.iter().any(|b| matches!(b, Block::Error(_))),
            "{:?}",
            t.blocks
        );
    }

    #[test]
    fn a_stored_turn_cut_short_by_contour_closing_knows_it_at_once() {
        // QA-030: the restarted daemon stores the cause with the message,
        // so the turn is right before its run log loads.
        let mut t = AssistantTurn::new();
        t.apply(RunFrame::Agent(AgentEvent::Error {
            message: "the daemon restarted while this run was in progress".into(),
            code: Some(od_contracts::DAEMON_RESTART_CODE.into()),
            terminal: true,
        }));
        assert_eq!(
            t.failure,
            Some(od_contracts::FailureCategory::DaemonRestart)
        );
        assert!(t.blocks.is_empty(), "{:?}", t.blocks);
    }

    #[test]
    fn a_turn_stopped_by_quitting_says_so_not_a_lost_connection() {
        // QA-114: ⌘Q mid-run ended the turn as "Lost the connection".
        use crate::guide::{RunPhase, run_phase, stopped_by_quit};
        use crate::i18n::{T, t};
        // Live: the run's end.
        let mut live = AssistantTurn::new();
        live.apply(decode_frame(
            "end",
            r#"{"status":"canceled","code":null,"terminalAt":1,"failureCategory":"app_quit","error":"the daemon stopped while this run was in progress"}"#,
        ));
        // Opened again: the stored events, with the files written before.
        let msg: Message = serde_json::from_value(json!({
            "id": "m2", "conversationId": "c1", "role": "assistant", "content": "",
            "position": 1, "createdAt": 1, "runId": "r9", "runStatus": "canceled",
            "events": [
                {"type": "tool_use", "id": "t1", "name": "Write", "input": {"file_path": "index.html", "content": "x"}},
                {"type": "error", "message": "Contour was quit while this run was in progress", "code": od_contracts::APP_QUIT_CODE, "terminal": true}
            ]
        }))
        .unwrap_or_else(|e| panic!("{e}"));
        let stored = AssistantTurn::from_stored(&msg);
        for t in [&live, &stored] {
            assert_eq!(run_phase(t), RunPhase::Stopped);
            assert!(stopped_by_quit(t), "{t:?}");
            assert!(
                !t.blocks.iter().any(|b| matches!(b, Block::Error(_))),
                "{:?}",
                t.blocks
            );
        }
        assert_eq!(stored.touched_files(), ["index.html"]);
        let hint = t(T::RunQuitHint);
        assert!(
            hint.contains("quit") && !hint.contains("connection"),
            "{hint}"
        );
        // A Stop is not a quit, nor is a crash.
        let mut stop = AssistantTurn::new();
        stop.apply(decode_frame(
            "end",
            r#"{"status":"canceled","code":null,"terminalAt":1}"#,
        ));
        assert!(!stopped_by_quit(&stop));
        let mut crash = AssistantTurn::new();
        crash.apply(decode_frame(
            "end",
            r#"{"status":"failed","code":null,"terminalAt":1,"failureCategory":"daemon_restart"}"#,
        ));
        assert!(!stopped_by_quit(&crash));
    }

    #[test]
    fn end_sets_state_and_reports_error_once() {
        let mut t = AssistantTurn::new();
        t.apply(RunFrame::Error("agent crashed".into()));
        t.apply(decode_frame(
            "end",
            r#"{"status":"failed","code":1,"terminalAt":1,"error":"agent crashed"}"#,
        ));
        assert_eq!(t.state, TurnState::Failed);
        assert_eq!(t.blocks, vec![Block::Error("agent crashed".into())]);
        assert!(!t.state.is_live());
    }

    /// A turn stored with its text once (#444) shows as the one stored with
    /// every delta: the text split by its tool calls, an `<od-next>` mark
    /// kept as text after the spans.
    #[test]
    fn a_turn_with_text_spans_shows_as_with_its_deltas() {
        let msg = |content: &str, events: Value| -> Message {
            serde_json::from_value(json!({
                "id": "m2", "conversationId": "c1", "role": "assistant", "content": content,
                "position": 1, "createdAt": 1, "runId": "r9", "runStatus": "succeeded",
                "events": events
            }))
            .unwrap_or_else(|e| panic!("{e}"))
        };
        let tool = json!({"type": "tool_use", "id": "t1", "name": "Write", "input": {"file_path": "a.html"}});
        let next = "<od-next key=\"k1\" value=\"More\"/>";
        let old = msg(
            "Xin chào bạn",
            json!([
                {"type": "text_delta", "delta": "Xin "},
                {"type": "text_delta", "delta": "chào"},
                tool.clone(),
                {"type": "text_delta", "delta": " bạn"},
                {"type": "text_delta", "delta": next}
            ]),
        );
        let new = msg(
            "Xin chào bạn",
            json!([
                {"type": "text_span", "bytes": "Xin chào".len()},
                tool,
                {"type": "text_span", "bytes": " bạn".len()},
                {"type": "text_delta", "delta": next}
            ]),
        );
        let (old, new) = (
            AssistantTurn::from_stored(&old),
            AssistantTurn::from_stored(&new),
        );
        assert_eq!(new.blocks, old.blocks);
        assert_eq!(new.blocks.len(), 3, "{:?}", new.blocks);
        assert_eq!(new.blocks[0], Block::Text("Xin chào".into()));
        // A span past the text, or off a character, shows nothing of it.
        let bad = msg(
            "chào",
            json!([{"type": "text_span", "bytes": 3}, {"type": "text_span", "bytes": 99}]),
        );
        // Nothing shown: the turn falls back to its `content`, as before.
        assert_eq!(
            AssistantTurn::from_stored(&bad).blocks,
            vec![Block::Text("chào".into())]
        );
    }

    #[test]
    fn rebuilds_from_stored_message() {
        let msg: Message = serde_json::from_value(json!({
            "id": "m2", "conversationId": "c1", "role": "assistant", "content": "",
            "position": 1, "createdAt": 1,
            "runId": "r9", "runStatus": "canceled", "startedAt": 1000,
            "events": [
                {"type": "text_delta", "delta": "partial"},
                {"type": "not_a_type"}
            ]
        }))
        .unwrap_or_else(|e| panic!("{e}"));
        let t = AssistantTurn::from_stored(&msg);
        assert_eq!(t.blocks, vec![Block::Text("partial".into())]);
        assert_eq!(t.state, TurnState::Canceled);
        assert_eq!(t.run_id.as_deref(), Some("r9"));
        assert_eq!(t.started_at, Some(1000), "the run clock survives a reload");
    }

    #[test]
    fn summaries() {
        assert_eq!(
            summarize_input("Bash", &json!({"command": "ls -la\nrm x"})),
            "ls -la"
        );
        assert_eq!(summarize_input("Grep", &json!({"pattern": "foo"})), "foo");
        assert_eq!(summarize_input("X", &json!({"n": 1})), "");
        let long = "a".repeat(300);
        assert_eq!(
            summarize_input("Bash", &json!({ "command": long }))
                .chars()
                .count(),
            SUMMARY_CHARS
        );
    }

    #[test]
    fn media_tasks_fold_in_by_id_in_start_order() {
        use od_contracts::{MediaTask, MediaTaskStatus};
        let task = |id: &str, status| MediaTask {
            task_id: id.into(),
            surface: "image".into(),
            model: "gpt-image-1".into(),
            status,
            progress: Vec::new(),
            file: None,
            error: None,
            started_at: 0,
            ended_at: None,
        };
        let mut turn = AssistantTurn::new();
        for t in [
            task("a", MediaTaskStatus::Running),
            task("b", MediaTaskStatus::Running),
            task("a", MediaTaskStatus::Done),
        ] {
            turn.apply(RunFrame::Agent(AgentEvent::Media { task: t }));
        }
        let got: Vec<(&str, MediaTaskStatus)> = turn
            .media
            .iter()
            .map(|m| (m.task_id.as_str(), m.status))
            .collect();
        assert_eq!(
            got,
            [
                ("a", MediaTaskStatus::Done),
                ("b", MediaTaskStatus::Running)
            ]
        );
    }

    #[test]
    fn jury_reports_fold_in_and_the_protocol_is_hidden() {
        use od_contracts::{CritiqueReport, CritiqueStatus};
        let mut turn = AssistantTurn::new();
        let report = CritiqueReport {
            status: CritiqueStatus::Shipped,
            composite: Some(8.6),
            ..CritiqueReport::default()
        };
        turn.apply(RunFrame::Agent(AgentEvent::Critique {
            report: report.clone(),
        }));
        assert_eq!(turn.critique, Some(report));
        assert_eq!(
            without_jury_protocol(
                "Intro <CRITIQUE_RUN v=\"1\"><ROUND n=\"1\">x</ROUND></CRITIQUE_RUN> done"
            ),
            "Intro  done"
        );
        assert_eq!(without_jury_protocol("a <CRITIQUE_RUN><ROUND"), "a ");
        assert_eq!(without_jury_protocol("plain"), "plain");
    }

    #[test]
    fn a_seed_fills_an_empty_composer_and_keeps_what_was_typed() {
        assert_eq!(seed_draft("", "Add a dark mode"), "Add a dark mode");
        assert_eq!(seed_draft("  \n", "Add a dark mode"), "Add a dark mode");
        assert_eq!(
            seed_draft("Make the logo bigger\n\n", "Add a dark mode"),
            "Make the logo bigger\nAdd a dark mode"
        );
        assert_eq!(seed_draft("  indented", "x"), "  indented\nx");
    }

    /// #663: a page in the answer never reads as chat text: while it
    /// streams, when the turn is done, and when the project is opened again.
    #[test]
    fn an_artifact_block_never_shows_as_prose() {
        let answer = "Here it is.\n<artifact identifier=\"index\" type=\"text/html\" title=\"T\"><!doctype html><h1>Hi</h1><question-form>x</question-form></artifact>\nTell me what to change.\n<od-next key=\"k1234567\" value=\"Add\"/>";
        let prose = |turn: &AssistantTurn| match turn.blocks.as_slice() {
            [Block::Text(text)] => readable_prose(text).into_owned(),
            other => panic!("{other:?}"),
        };
        let mut turn = AssistantTurn::new();
        for c in answer.chars() {
            turn.apply(RunFrame::Agent(AgentEvent::TextDelta { delta: c.into() }));
            let shown = prose(&turn);
            for html in ["<artifact ", "doctype", "<h1", "question-form"] {
                assert!(!shown.contains(html), "{shown:?}");
            }
        }
        assert_eq!(prose(&turn), "Here it is.\n\nTell me what to change.");
        let [Block::Text(kept)] = turn.blocks.as_slice() else {
            panic!("one text block");
        };
        assert_eq!(kept, answer, "the turn keeps the block");
    }

    /// A block is hidden for good only when its file was written; else the
    /// turn offers what it held.
    #[test]
    fn a_block_that_became_no_file_is_offered() {
        let whole = "Hi <artifact identifier=\"index\" type=\"text/html\"><h1>A</h1></artifact>";
        let cut = "Hi <artifact identifier=\"index\" type=\"text/html\"><h1>A";
        let offers = |text: &str, state, written: bool| {
            let mut t = AssistantTurn::new();
            t.apply(RunFrame::Agent(AgentEvent::TextDelta {
                delta: text.into(),
            }));
            if written {
                t.apply(RunFrame::Agent(AgentEvent::ToolUse {
                    id: "artifact-1".into(),
                    name: "Write".into(),
                    input: serde_json::json!({"file_path": "/p/index.html"}),
                }));
            }
            t.state = state;
            t.unsaved_files(text)
        };
        let page = |html: &str| vec![("index.html".to_owned(), html.to_owned())];
        assert_eq!(offers(whole, TurnState::Running, false), []);
        assert_eq!(offers(whole, TurnState::Succeeded, true), []);
        assert_eq!(
            offers(whole, TurnState::Succeeded, false),
            page("<h1>A</h1>")
        );
        assert_eq!(offers(whole, TurnState::Failed, false), page("<h1>A</h1>"));
        assert_eq!(offers(cut, TurnState::Running, false), []);
        assert_eq!(offers(cut, TurnState::Failed, false), page("<h1>A"));
        assert_eq!(offers(cut, TurnState::Canceled, false), page("<h1>A"));
        assert_eq!(offers("Hi", TurnState::Succeeded, false), []);
    }

    /// Claude writes `gamma.html` with its own tool, then repeats it in a
    /// block (a recorded turn): nothing there is unsaved.
    #[test]
    fn a_file_the_agent_wrote_itself_is_not_unsaved() {
        let recording = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../od-runtime/tests/fixtures/golden/claude-2.1.259-partial-same-turn-echo.events.jsonl"
        );
        let mut turn = AssistantTurn::new();
        for line in std::fs::read_to_string(recording).unwrap().lines() {
            turn.apply(crate::events::decode_frame("agent", line));
        }
        turn.state = TurnState::Succeeded;
        let text = turn.text();
        assert!(text.contains("<artifact type=\"text/html\" title=\"Gamma\">"));
        assert_eq!(turn.unsaved_files(&text), []);
        assert!(turn.used_tools());
        // Not when that write failed, or was cut before its result.
        for result in [Some(true), None] {
            for b in &mut turn.blocks {
                if let Block::Tool(c) = b {
                    c.result = result;
                }
            }
            assert_eq!(turn.unsaved_files(&text).len(), 1, "{result:?}");
        }
    }

    #[test]
    fn next_step_markers_fold_in_and_never_show_as_prose() {
        let mut turn = AssistantTurn::new();
        turn.apply(RunFrame::Agent(AgentEvent::NextSteps {
            suggestions: vec!["Add a pricing table".into()],
        }));
        assert_eq!(turn.suggestions, ["Add a pricing table"]);
        let text = "Built it.\n<od-next key=\"k1234567\" value=\"Add a pricing table\"/>";
        assert_eq!(readable_prose(text), "Built it.");
        // Still streaming: the half-written marker is held back.
        assert_eq!(readable_prose("Built it.\n<od-next key=\"k12"), "Built it.");
        assert_eq!(
            readable_prose("A <CRITIQUE_RUN>x</CRITIQUE_RUN> b\n<od-next key=\"k\" value=\"v\"/>"),
            "A  b"
        );
        assert_eq!(readable_prose("plain"), "plain");
    }
}
