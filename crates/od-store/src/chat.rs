//! Conversations, messages, run event batches and agent sessions
//! (spec 3.3).

use crate::error::{Result, StoreError};
use crate::paths::is_safe_id;
use crate::store::Store;
use od_contracts::{
    Conversation, CreateConversationRequest, Message, MessageKeep, MessageRole, RunStatus,
    SessionMode, TurnSkill,
};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::Value;

/// One row of `agent_sessions`, keyed by (conversation, agent).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentSession {
    pub conversation_id: String,
    pub agent_id: String,
    pub session_id: String,
    pub stable_prompt_hash: Option<String>,
    pub model: Option<String>,
    pub cwd: Option<String>,
    /// The assistant message this session last produced (resume cursor).
    pub last_message_id: Option<String>,
}

/// The two messages a run starts with.
#[derive(Debug, Clone)]
pub struct NewTurn<'a> {
    pub conversation_id: &'a str,
    pub user_message_id: &'a str,
    pub assistant_message_id: &'a str,
    pub content: &'a str,
    /// What the agent got, for a prepared turn (its `content` is what the
    /// chat shows); `None` for a message the user wrote.
    pub prepared_message: Option<&'a str>,
    pub attachments: &'a [String],
    pub agent_id: &'a str,
    pub run_id: &'a str,
    /// The skills the turn asked for, kept with the assistant message.
    pub skills: &'a [TurnSkill],
}

fn mode_str(mode: SessionMode) -> &'static str {
    match mode {
        SessionMode::Design => "design",
        SessionMode::Plan => "plan",
        SessionMode::Chat => "chat",
    }
}

fn parse_mode(raw: &str) -> SessionMode {
    match raw {
        "plan" => SessionMode::Plan,
        "chat" => SessionMode::Chat,
        _ => SessionMode::Design,
    }
}

fn parse_status(raw: Option<String>) -> Option<RunStatus> {
    match raw.as_deref()? {
        "running" => Some(RunStatus::Running),
        "succeeded" => Some(RunStatus::Succeeded),
        "failed" => Some(RunStatus::Failed),
        "canceled" => Some(RunStatus::Canceled),
        _ => None,
    }
}

fn conversation_from_row(row: &Row<'_>) -> rusqlite::Result<Conversation> {
    let mode: String = row.get(3)?;
    Ok(Conversation {
        id: row.get(0)?,
        project_id: row.get(1)?,
        title: row.get(2)?,
        session_mode: parse_mode(&mode),
        created_at: row.get(4)?,
        updated_at: row.get(5)?,
    })
}

/// The turns still marked running at start-up; the partial index
/// `idx_messages_running` keeps it off the rest of the table.
const INTERRUPTED_MESSAGES: &str = "SELECT id, content, last_run_event_id, run_id FROM messages \
     WHERE run_status = 'running'";

const CONVERSATION_COLUMNS: &str = "id, project_id, title, session_mode, created_at, updated_at";
const MESSAGE_COLUMNS: &str = "id, conversation_id, role, content, agent_id, run_id, run_status, \
     last_run_event_id, position, events_json, attachments_json, started_at, ended_at, created_at, \
     prepared_message, skills_json, keep_json";

fn json_list<T: serde::de::DeserializeOwned>(raw: Option<String>) -> Vec<T> {
    raw.and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// The string a `{"type": <kind>, "delta": …}` event adds, if it is one.
fn delta_of<'a>(event: &'a Value, kind: &str) -> Option<&'a str> {
    let obj = event.as_object()?;
    if obj.len() != 2 || obj.get("type")?.as_str()? != kind {
        return None;
    }
    obj.get("delta")?.as_str()
}

/// How many leading bytes `a` and `b` share, at a char boundary of both.
fn common_prefix(a: &str, b: &str) -> usize {
    let mut n = a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count();
    while !a.is_char_boundary(n) || !b.is_char_boundary(n) {
        n -= 1;
    }
    n
}

/// A message's events with its text stored once (#444): a run of
/// `text_delta`s becomes one, and each run's text that `content` holds
/// next (from its start, in order) becomes a
/// [`od_contracts::STORED_TEXT_SPAN`] of its length. From the first text
/// `content` does not hold (a `<od-next>` mark taken out, an attempt
/// retried) the rest stays `text_delta`, so the chat shows the same text
/// as before. A run of `thinking_delta`s becomes one. Spans already there
/// count; anything else is kept as it is. The chat renders the same turn
/// from either form (`od-ui` `Turn::from_stored`).
#[must_use]
pub fn compact_events(events: Vec<Value>, content: &str) -> Vec<Value> {
    #[derive(PartialEq)]
    enum Run {
        None,
        Text,
        Thinking,
    }
    let mut out: Vec<Value> = Vec::with_capacity(events.len().min(64));
    let mut pending = String::new();
    let mut run = Run::None;
    // Where the next span starts in `content`; `None` once a text was not
    // found there.
    let mut cursor = Some(0usize);
    let flush = |out: &mut Vec<Value>,
                 pending: &mut String,
                 run: &Run,
                 cursor: &mut Option<usize>| {
        if pending.is_empty() {
            return;
        }
        let text = std::mem::take(pending);
        match run {
            Run::Thinking => out.push(serde_json::json!({"type": "thinking_delta", "delta": text})),
            Run::Text => {
                let held = cursor.map_or(0, |at| {
                    common_prefix(content.get(at..).unwrap_or(""), &text)
                });
                if held > 0 {
                    out.push(
                        serde_json::json!({"type": od_contracts::STORED_TEXT_SPAN, "bytes": held}),
                    );
                    *cursor = cursor.map(|at| at + held);
                }
                if held < text.len() {
                    out.push(serde_json::json!({"type": "text_delta", "delta": &text[held..]}));
                    *cursor = None;
                }
            }
            Run::None => {}
        }
    };
    for event in events {
        let next = if delta_of(&event, "text_delta").is_some() {
            Run::Text
        } else if delta_of(&event, "thinking_delta").is_some() {
            Run::Thinking
        } else {
            Run::None
        };
        if next != run {
            flush(&mut out, &mut pending, &run, &mut cursor);
            run = next;
        }
        match run {
            Run::Text => pending.push_str(delta_of(&event, "text_delta").unwrap_or_default()),
            Run::Thinking => {
                pending.push_str(delta_of(&event, "thinking_delta").unwrap_or_default())
            }
            Run::None => {
                if let Some(n) = span_bytes(&event) {
                    cursor = cursor.and_then(|at| at.checked_add(n));
                }
                out.push(event);
            }
        }
    }
    flush(&mut out, &mut pending, &run, &mut cursor);
    out
}

/// The length of a [`od_contracts::STORED_TEXT_SPAN`] event.
fn span_bytes(event: &Value) -> Option<usize> {
    if event.get("type")?.as_str()? != od_contracts::STORED_TEXT_SPAN {
        return None;
    }
    usize::try_from(event.get("bytes")?.as_u64()?).ok()
}

/// [`compact_events`] undone: each span back as the `text_delta` of the
/// `content` it stands for (a transcript export carries the text where it
/// was). A span past the end of `content` is left out.
#[must_use]
pub fn expand_text_spans(events: Vec<Value>, content: &str) -> Vec<Value> {
    let mut cursor = 0usize;
    events
        .into_iter()
        .filter_map(|event| match span_bytes(&event) {
            Some(n) => {
                let text = content.get(cursor..cursor.checked_add(n)?)?;
                cursor += n;
                Some(serde_json::json!({"type": "text_delta", "delta": text}))
            }
            None => Some(event),
        })
        .collect()
}

fn message_from_row(row: &Row<'_>) -> rusqlite::Result<Message> {
    let role: String = row.get(2)?;
    let last: Option<i64> = row.get(7)?;
    let content: String = row.get(3)?;
    // A message stored before #444 holds every delta: sent compact too.
    let events = compact_events(json_list(row.get(9)?), &content);
    Ok(Message {
        id: row.get(0)?,
        conversation_id: row.get(1)?,
        role: role_of(&role),
        content,
        agent_id: row.get(4)?,
        run_id: row.get(5)?,
        run_status: parse_status(row.get(6)?),
        last_run_event_id: last.and_then(|v| u64::try_from(v).ok()),
        position: row.get(8)?,
        events,
        attachments: json_list(row.get(10)?),
        started_at: row.get(11)?,
        ended_at: row.get(12)?,
        created_at: row.get(13)?,
        prepared_message: row.get(14)?,
        skills: json_list(row.get(15)?),
        keep: row
            .get::<_, Option<String>>(16)?
            .and_then(|raw| serde_json::from_str(&raw).ok()),
    })
}

/// A stored role. Anything but `assistant` and `keep` is a user's, as
/// before #602.
fn role_of(raw: &str) -> MessageRole {
    match raw {
        "assistant" => MessageRole::Assistant,
        "keep" => MessageRole::Keep,
        _ => MessageRole::User,
    }
}

fn get_conversation(conn: &Connection, id: &str) -> Result<Option<Conversation>> {
    Ok(conn
        .query_row(
            &format!("SELECT {CONVERSATION_COLUMNS} FROM conversations WHERE id = ?1"),
            [id],
            conversation_from_row,
        )
        .optional()?)
}

/// Position of `message_id` in `conversation_id`, the last message a fork keeps.
fn fork_position(conn: &Connection, conversation_id: &str, message_id: &str) -> Result<i64> {
    conn.query_row(
        "SELECT position FROM messages WHERE id = ?1 AND conversation_id = ?2",
        params![message_id, conversation_id],
        |r| r.get(0),
    )
    .optional()?
    .ok_or_else(|| StoreError::BadRequest("fork message not found".into()))
}

/// Copies messages up to position `upto` under fresh ids. A turn still
/// running in the source ends up canceled in the copy: its run stays with
/// the source conversation.
fn copy_messages(conn: &Connection, from: &str, to: &str, upto: i64) -> Result<()> {
    conn.execute(
        "INSERT INTO messages (id, conversation_id, role, content, agent_id, run_id, run_status, \
           last_run_event_id, position, events_json, attachments_json, comment_attachments_json, \
           produced_files_json, feedback_json, started_at, ended_at, created_at, prepared_message, \
           skills_json, run_incomplete, keep_json) \
         SELECT lower(hex(randomblob(16))), ?2, role, content, agent_id, run_id, \
           CASE WHEN run_status = 'running' THEN 'canceled' ELSE run_status END, \
           last_run_event_id, position, events_json, attachments_json, comment_attachments_json, \
           produced_files_json, feedback_json, started_at, ended_at, created_at, prepared_message, \
           skills_json, run_incomplete, keep_json \
         FROM messages WHERE conversation_id = ?1 AND position <= ?3",
        params![from, to, upto],
    )?;
    Ok(())
}

fn next_position(conn: &Connection, conversation_id: &str) -> Result<i64> {
    Ok(conn.query_row(
        "SELECT COALESCE(MAX(position), -1) + 1 FROM messages WHERE conversation_id = ?1",
        [conversation_id],
        |r| r.get(0),
    )?)
}

fn touch_conversation(conn: &Connection, id: &str, now: i64) -> Result<()> {
    conn.execute(
        "UPDATE conversations SET updated_at = MAX(updated_at, ?2) WHERE id = ?1",
        params![id, now],
    )?;
    Ok(())
}

fn i64_of(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}

impl Store {
    /// Newest first.
    ///
    /// # Errors
    /// [`StoreError::ProjectNotFound`] or SQLite errors.
    pub fn list_conversations(&self, project_id: &str) -> Result<Vec<Conversation>> {
        self.get_project(project_id)?;
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(&format!(
                "SELECT {CONVERSATION_COLUMNS} FROM conversations WHERE project_id = ?1 \
                 ORDER BY updated_at DESC, id"
            ))?;
            let rows = stmt.query_map([project_id], conversation_from_row)?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    /// # Errors
    /// [`StoreError::ProjectNotFound`], [`StoreError::BadRequest`] for an
    /// unsafe or taken id.
    pub fn create_conversation(
        &self,
        project_id: &str,
        req: CreateConversationRequest,
    ) -> Result<Conversation> {
        self.get_project(project_id)?;
        let id = match req.id {
            Some(id) if is_safe_id(&id) => id,
            Some(_) => return Err(StoreError::BadRequest("invalid conversation id".into())),
            None => uuid::Uuid::new_v4().to_string(),
        };
        let seed = match req.seed_from_conversation_id.as_deref() {
            Some(src) => Some(self.get_conversation(project_id, src)?.id),
            None => None,
        };
        let now = crate::now_ms();
        let mode = req.session_mode.unwrap_or_default();
        let title = req.title.filter(|t| !t.trim().is_empty());
        self.with_conn(|conn| {
            if get_conversation(conn, &id)?.is_some() {
                return Err(StoreError::BadRequest("conversation id already exists".into()));
            }
            let fork_upto = match (&seed, req.fork_after_message_id.as_deref()) {
                (Some(src), Some(mid)) => Some(fork_position(conn, src, mid)?),
                (Some(_), None) => Some(i64::MAX),
                (None, _) => None,
            };
            conn.execute(
                "INSERT INTO conversations (id, project_id, title, session_mode, created_at, updated_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
                params![id, project_id, title, mode_str(mode), now],
            )?;
            if let (Some(src), Some(upto)) = (&seed, fork_upto) {
                copy_messages(conn, src, &id, upto)?;
            }
            Ok(Conversation {
                id: id.clone(),
                project_id: project_id.to_owned(),
                title,
                session_mode: mode,
                created_at: now,
                updated_at: now,
            })
        })
    }

    /// The conversation, checked to belong to `project_id`.
    ///
    /// # Errors
    /// [`StoreError::ConversationNotFound`] or SQLite errors.
    pub fn get_conversation(&self, project_id: &str, id: &str) -> Result<Conversation> {
        self.with_conn(|conn| get_conversation(conn, id))?
            .filter(|c| c.project_id == project_id)
            .ok_or(StoreError::ConversationNotFound)
    }

    /// Changes a conversation's session mode or title. The next run of
    /// the conversation uses the new mode.
    ///
    /// # Errors
    /// [`StoreError::ConversationNotFound`] or SQLite errors.
    pub fn update_conversation(
        &self,
        project_id: &str,
        id: &str,
        req: od_contracts::UpdateConversationRequest,
    ) -> Result<Conversation> {
        let mut conversation = self.get_conversation(project_id, id)?;
        if let Some(mode) = req.session_mode {
            conversation.session_mode = mode;
        }
        if let Some(title) = req.title {
            conversation.title = Some(title.trim().to_owned()).filter(|t| !t.is_empty());
        }
        conversation.updated_at = crate::now_ms().max(conversation.updated_at);
        self.with_conn(|conn| {
            conn.execute(
                "UPDATE conversations SET session_mode = ?2, title = ?3, updated_at = ?4 WHERE id = ?1",
                params![
                    id,
                    mode_str(conversation.session_mode),
                    conversation.title,
                    conversation.updated_at
                ],
            )?;
            Ok(())
        })?;
        Ok(conversation)
    }

    /// Deletes a conversation; its messages, comments and agent sessions go
    /// with it (`ON DELETE CASCADE`). Returns the project's conversations
    /// left, newest first.
    ///
    /// # Errors
    /// [`StoreError::ConversationNotFound`] or SQLite errors.
    pub fn delete_conversation(&self, project_id: &str, id: &str) -> Result<Vec<Conversation>> {
        self.get_conversation(project_id, id)?;
        self.with_conn(|conn| {
            conn.execute("DELETE FROM conversations WHERE id = ?1", [id])?;
            Ok(())
        })?;
        self.list_conversations(project_id)
    }

    /// The project's most recently updated conversation, created when the
    /// project has none.
    ///
    /// # Errors
    /// Project or SQLite errors.
    pub fn latest_or_new_conversation(&self, project_id: &str) -> Result<Conversation> {
        match self.list_conversations(project_id)?.into_iter().next() {
            Some(c) => Ok(c),
            None => self.create_conversation(project_id, CreateConversationRequest::default()),
        }
    }

    /// In position order.
    ///
    /// # Errors
    /// SQLite errors.
    pub fn list_messages(&self, conversation_id: &str) -> Result<Vec<Message>> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(&format!(
                "SELECT {MESSAGE_COLUMNS} FROM messages WHERE conversation_id = ?1 ORDER BY position, created_at"
            ))?;
            let rows = stmt.query_map([conversation_id], message_from_row)?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    /// # Errors
    /// SQLite errors.
    pub fn get_message(&self, id: &str) -> Result<Option<Message>> {
        self.with_conn(|conn| {
            Ok(conn
                .query_row(
                    &format!("SELECT {MESSAGE_COLUMNS} FROM messages WHERE id = ?1"),
                    [id],
                    message_from_row,
                )
                .optional()?)
        })
    }

    /// Creates or replaces a client-authored message's content.
    ///
    /// # Errors
    /// [`StoreError::BadRequest`] for an unsafe id, a message of another
    /// conversation, or a keep turn's role (only a keep makes one,
    /// [`Self::add_keep_message`]); SQLite errors.
    pub fn upsert_message(
        &self,
        conversation_id: &str,
        id: &str,
        role: MessageRole,
        content: &str,
        agent_id: Option<&str>,
    ) -> Result<Message> {
        if !is_safe_id(id) {
            return Err(StoreError::BadRequest("invalid message id".into()));
        }
        if role == MessageRole::Keep {
            return Err(StoreError::BadRequest(
                "a keep turn's message is made by its keep".into(),
            ));
        }
        let now = crate::now_ms();
        self.with_conn(|conn| {
            let existing: Option<String> = conn
                .query_row(
                    "SELECT conversation_id FROM messages WHERE id = ?1",
                    [id],
                    |r| r.get(0),
                )
                .optional()?;
            match existing {
                Some(c) if c != conversation_id => {
                    return Err(StoreError::BadRequest(
                        "message belongs to another conversation".into(),
                    ));
                }
                Some(_) => {
                    conn.execute(
                        "UPDATE messages SET content = ?2, agent_id = COALESCE(?3, agent_id) WHERE id = ?1",
                        params![id, content, agent_id],
                    )?;
                }
                None => {
                    let position = next_position(conn, conversation_id)?;
                    let role = if role == MessageRole::Assistant {
                        "assistant"
                    } else {
                        "user"
                    };
                    conn.execute(
                        "INSERT INTO messages (id, conversation_id, role, content, agent_id, position, created_at) \
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                        params![id, conversation_id, role, content, agent_id, position, now],
                    )?;
                }
            }
            touch_conversation(conn, conversation_id, now)?;
            Ok(())
        })?;
        self.get_message(id)?
            .ok_or_else(|| StoreError::BadRequest("message vanished".into()))
    }

    /// The row of the keep turn `run_id` (#602) at the end of
    /// `conversation_id`: role `keep`, `keep` saying what it kept, no run
    /// status (it never runs, never resumes an agent, and the Projects
    /// poll does not read it). One per keep in a conversation: asked again,
    /// the row there is answered as it is.
    ///
    /// # Errors
    /// [`StoreError::BadRequest`] for an id that is not a keep's;
    /// [`StoreError::ConversationNotFound`]; SQLite errors.
    pub fn add_keep_message(
        &self,
        conversation_id: &str,
        run_id: &str,
        content: &str,
        keep: &MessageKeep,
    ) -> Result<Message> {
        if !crate::checkpoints::is_keep_id(run_id) || !is_safe_id(run_id) {
            return Err(StoreError::BadRequest("not a keep turn".into()));
        }
        let now = crate::now_ms();
        let keep_json = serde_json::to_string(keep)?;
        let id = self.with_conn(|conn| {
            conn.execute_batch("BEGIN IMMEDIATE")?;
            let result =
                (|| {
                    let there: Option<String> = conn
                        .query_row(
                            "SELECT id FROM conversations WHERE id = ?1",
                            [conversation_id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if there.is_none() {
                        return Err(StoreError::ConversationNotFound);
                    }
                    let made: Option<String> = conn
                        .query_row(
                            "SELECT id FROM messages WHERE conversation_id = ?1 AND run_id = ?2 \
                         AND role = 'keep'",
                            params![conversation_id, run_id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if let Some(id) = made {
                        return Ok(id);
                    }
                    let id = uuid::Uuid::new_v4().simple().to_string();
                    let position = next_position(conn, conversation_id)?;
                    conn.execute(
                    "INSERT INTO messages (id, conversation_id, role, content, run_id, position, \
                     started_at, ended_at, created_at, keep_json) \
                     VALUES (?1, ?2, 'keep', ?3, ?4, ?5, ?6, ?6, ?6, ?7)",
                    params![id, conversation_id, content, run_id, position, now, keep_json],
                )?;
                    touch_conversation(conn, conversation_id, now)?;
                    Ok(id)
                })();
            match result {
                Ok(id) => {
                    conn.execute_batch("COMMIT")?;
                    Ok(id)
                }
                Err(err) => {
                    let _ = conn.execute_batch("ROLLBACK");
                    Err(err)
                }
            }
        })?;
        self.get_message(&id)?
            .ok_or_else(|| StoreError::BadRequest("message vanished".into()))
    }

    /// The conversations a run's message is in: one, or more when a fork
    /// copied it (oldest first); none for a run of no message.
    ///
    /// # Errors
    /// SQLite errors.
    pub fn conversations_of_run(&self, run_id: &str) -> Result<Vec<String>> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT DISTINCT m.conversation_id, c.created_at FROM messages m \
                 JOIN conversations c ON c.id = m.conversation_id \
                 WHERE m.run_id = ?1 ORDER BY c.created_at, m.conversation_id",
            )?;
            let rows = stmt.query_map([run_id], |r| r.get::<_, String>(0))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    /// Inserts the user message and the running assistant placeholder in
    /// one transaction.
    ///
    /// # Errors
    /// [`StoreError::BadRequest`] for unsafe or existing ids.
    pub fn begin_turn(&self, turn: &NewTurn<'_>) -> Result<()> {
        if !is_safe_id(turn.user_message_id) || !is_safe_id(turn.assistant_message_id) {
            return Err(StoreError::BadRequest("invalid message id".into()));
        }
        let now = crate::now_ms();
        let attachments = serde_json::to_string(turn.attachments)?;
        let skills = serde_json::to_string(turn.skills)?;
        self.with_conn(|conn| {
            conn.execute_batch("BEGIN IMMEDIATE")?;
            let result = (|| {
                for id in [turn.user_message_id, turn.assistant_message_id] {
                    let taken: Option<i64> = conn
                        .query_row("SELECT 1 FROM messages WHERE id = ?1", [id], |r| r.get(0))
                        .optional()?;
                    if taken.is_some() {
                        return Err(StoreError::BadRequest(format!("message {id} already exists")));
                    }
                }
                let position = next_position(conn, turn.conversation_id)?;
                conn.execute(
                    "INSERT INTO messages (id, conversation_id, role, content, agent_id, position, \
                     attachments_json, created_at, prepared_message) \
                     VALUES (?1, ?2, 'user', ?3, ?4, ?5, ?6, ?7, ?8)",
                    params![
                        turn.user_message_id,
                        turn.conversation_id,
                        turn.content,
                        turn.agent_id,
                        position,
                        attachments,
                        now,
                        turn.prepared_message
                    ],
                )?;
                conn.execute(
                    "INSERT INTO messages (id, conversation_id, role, content, agent_id, run_id, run_status, \
                     position, started_at, created_at, skills_json) \
                     VALUES (?1, ?2, 'assistant', '', ?3, ?4, 'running', ?5, ?6, ?6, ?7)",
                    params![
                        turn.assistant_message_id,
                        turn.conversation_id,
                        turn.agent_id,
                        turn.run_id,
                        position + 1,
                        now,
                        skills
                    ],
                )?;
                touch_conversation(conn, turn.conversation_id, now)
            })();
            match result {
                Ok(()) => {
                    conn.execute_batch("COMMIT")?;
                    Ok(())
                }
                Err(err) => {
                    let _ = conn.execute_batch("ROLLBACK");
                    Err(err)
                }
            }
        })
    }

    /// Appends one batch of `agent` payloads written while the run streams.
    ///
    /// # Errors
    /// SQLite errors.
    pub fn append_event_batch(
        &self,
        message_id: &str,
        run_id: &str,
        seq: i64,
        events: &[Value],
        last_event_id: u64,
    ) -> Result<()> {
        let json = serde_json::to_string(events)?;
        self.with_conn(|conn| {
            conn.execute(
                "INSERT OR REPLACE INTO message_event_batches \
                 (message_id, run_id, seq, events_json, last_event_id, created_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    message_id,
                    run_id,
                    seq,
                    json,
                    i64_of(last_event_id),
                    crate::now_ms()
                ],
            )?;
            conn.execute(
                "UPDATE messages SET last_run_event_id = ?2 WHERE id = ?1",
                params![message_id, i64_of(last_event_id)],
            )?;
            Ok(())
        })
    }

    /// Ends the assistant message: folds its batches into `events_json`,
    /// deletes them, stores the final text and status.
    ///
    /// # Errors
    /// SQLite or JSON errors.
    pub fn finish_assistant_message(
        &self,
        message_id: &str,
        content: &str,
        status: RunStatus,
        last_event_id: u64,
    ) -> Result<()> {
        let now = crate::now_ms();
        self.with_conn(|conn| {
            conn.execute_batch("BEGIN IMMEDIATE")?;
            let result = (|| {
                let mut stmt = conn.prepare(
                    "SELECT events_json FROM message_event_batches WHERE message_id = ?1 ORDER BY seq",
                )?;
                let batches = stmt
                    .query_map([message_id], |r| r.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                drop(stmt);
                let mut events: Vec<Value> = Vec::new();
                for batch in batches {
                    events.extend(serde_json::from_str::<Vec<Value>>(&batch)?);
                }
                // The text once, in `content` (#444).
                let events = compact_events(events, content);
                // Read once here, so the Projects poll reads no events (#522).
                let incomplete = crate::manage::unfinished(&events);
                conn.execute(
                    "UPDATE messages SET content = ?2, run_status = ?3, last_run_event_id = ?4, \
                     events_json = ?5, ended_at = ?6, run_incomplete = ?7 WHERE id = ?1",
                    params![
                        message_id,
                        content,
                        status.as_str(),
                        i64_of(last_event_id),
                        serde_json::to_string(&events)?,
                        now,
                        incomplete
                    ],
                )?;
                conn.execute(
                    "DELETE FROM message_event_batches WHERE message_id = ?1",
                    [message_id],
                )?;
                Ok(())
            })();
            match result {
                Ok(()) => {
                    conn.execute_batch("COMMIT")?;
                    Ok(())
                }
                Err(err) => {
                    let _ = conn.execute_batch("ROLLBACK");
                    Err(err)
                }
            }
        })
    }

    /// At startup: messages still marked running belong to runs that died
    /// with the daemon. Their batches are folded in, closed by an `error`
    /// event coded [`od_contracts::DAEMON_RESTART_CODE`] (so the chat can
    /// say Contour closed, without the run's log), and they become failed.
    ///
    /// # Errors
    /// SQLite or JSON errors.
    pub fn fail_interrupted_messages(&self) -> Result<usize> {
        type Row = (String, String, Option<i64>, Option<String>);
        let ids: Vec<Row> = self.with_conn(|conn| {
            let mut stmt = conn.prepare(INTERRUPTED_MESSAGES)?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        let cause = serde_json::to_value(od_contracts::AgentEvent::Error {
            message: "the daemon restarted while this run was in progress".to_owned(),
            code: Some(od_contracts::DAEMON_RESTART_CODE.to_owned()),
            terminal: true,
        })?;
        for (id, content, last, run_id) in &ids {
            let last = last.and_then(|v| u64::try_from(v).ok()).unwrap_or(0);
            self.append_event_batch(
                id,
                run_id.as_deref().unwrap_or_default(),
                i64::MAX,
                std::slice::from_ref(&cause),
                last,
            )?;
            self.finish_assistant_message(id, content, RunStatus::Failed, last)?;
        }
        // Comments a dead run was applying go back to the next turn.
        self.with_conn(|conn| {
            conn.execute(
                "UPDATE preview_comments SET status = 'attached', updated_at = ?1 \
                 WHERE status = 'applying'",
                [crate::now_ms()],
            )?;
            Ok(())
        })?;
        Ok(ids.len())
    }

    /// # Errors
    /// SQLite errors.
    pub fn get_agent_session(
        &self,
        conversation_id: &str,
        agent_id: &str,
    ) -> Result<Option<AgentSession>> {
        self.with_conn(|conn| {
            Ok(conn
                .query_row(
                    "SELECT session_id, stable_prompt_hash, model, cwd, last_message_id \
                     FROM agent_sessions WHERE conversation_id = ?1 AND agent_id = ?2",
                    params![conversation_id, agent_id],
                    |r| {
                        Ok(AgentSession {
                            conversation_id: conversation_id.to_owned(),
                            agent_id: agent_id.to_owned(),
                            session_id: r.get(0)?,
                            stable_prompt_hash: r.get(1)?,
                            model: r.get(2)?,
                            cwd: r.get(3)?,
                            last_message_id: r.get(4)?,
                        })
                    },
                )
                .optional()?)
        })
    }

    /// # Errors
    /// SQLite errors.
    pub fn save_agent_session(&self, s: &AgentSession) -> Result<()> {
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO agent_sessions (conversation_id, agent_id, session_id, stable_prompt_hash, \
                 model, cwd, last_message_id, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) \
                 ON CONFLICT(conversation_id, agent_id) DO UPDATE SET session_id = excluded.session_id, \
                 stable_prompt_hash = excluded.stable_prompt_hash, model = excluded.model, \
                 cwd = excluded.cwd, last_message_id = excluded.last_message_id, \
                 updated_at = excluded.updated_at",
                params![
                    s.conversation_id,
                    s.agent_id,
                    s.session_id,
                    s.stable_prompt_hash,
                    s.model,
                    s.cwd,
                    s.last_message_id,
                    crate::now_ms()
                ],
            )?;
            Ok(())
        })
    }

    /// # Errors
    /// SQLite errors.
    pub fn delete_agent_session(&self, conversation_id: &str, agent_id: &str) -> Result<()> {
        self.with_conn(|conn| {
            conn.execute(
                "DELETE FROM agent_sessions WHERE conversation_id = ?1 AND agent_id = ?2",
                params![conversation_id, agent_id],
            )?;
            Ok(())
        })
    }

    /// The newest assistant message that finished successfully. The
    /// current run's placeholder is `running`, so it never qualifies.
    ///
    /// # Errors
    /// SQLite errors.
    pub fn latest_completed_assistant_id(&self, conversation_id: &str) -> Result<Option<String>> {
        self.with_conn(|conn| {
            Ok(conn
                .query_row(
                    "SELECT id FROM messages WHERE conversation_id = ?1 AND role = 'assistant' \
                     AND (run_status IS NULL OR run_status = 'succeeded') \
                     ORDER BY position DESC LIMIT 1",
                    params![conversation_id],
                    |r| r.get(0),
                )
                .optional()?)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DataDir;
    use od_contracts::CreateProjectRequest;
    use serde_json::json;

    /// Start-up's look for interrupted turns reads the partial index, not
    /// the whole table (a 174 MB chat history took 0.49 s cold).
    #[test]
    fn interrupted_turns_are_found_through_their_index() {
        let tmp = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let store = Store::open(DataDir::new(tmp.path())).unwrap_or_else(|e| panic!("{e}"));
        let plan: Vec<String> = store
            .with_conn(|conn| {
                let mut stmt =
                    conn.prepare(&format!("EXPLAIN QUERY PLAN {INTERRUPTED_MESSAGES}"))?;
                let rows = stmt.query_map([], |r| r.get::<_, String>(3))?;
                Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
            })
            .unwrap_or_else(|e| panic!("{e}"));
        assert!(
            plan.iter()
                .any(|d| d.contains("USING INDEX idx_messages_running")),
            "{plan:?}"
        );
        assert!(
            !plan.iter().any(|d| d.starts_with("SCAN messages")),
            "{plan:?}"
        );
    }

    #[test]
    fn fork_copies_messages_up_to_the_fork_point() {
        let tmp = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let store = Store::open(DataDir::new(tmp.path())).unwrap_or_else(|e| panic!("{e}"));
        let (project, conv) = store
            .create_project(CreateProjectRequest {
                name: "p".into(),
                ..CreateProjectRequest::default()
            })
            .unwrap_or_else(|e| panic!("{e}"));
        // u1 is a prepared turn: the agent got more than the chat shows.
        let picked = [TurnSkill {
            id: "article-magazine".into(),
            source: od_contracts::SkillSource::Mention,
            found: true,
            kind: Some(od_contracts::TurnSkillKind::Skill),
        }];
        for (u, a, run, prepared, skills) in [
            ("u1", "a1", "r1", Some("u1 in full"), &picked[..]),
            ("u2", "a2", "r2", None, &[][..]),
        ] {
            store
                .begin_turn(&NewTurn {
                    prepared_message: prepared,
                    conversation_id: &conv,
                    user_message_id: u,
                    assistant_message_id: a,
                    content: u,
                    attachments: &[],
                    agent_id: "claude",
                    run_id: run,
                    skills,
                })
                .unwrap_or_else(|e| panic!("{e}"));
        }
        let fork = |after: Option<&str>| {
            store.create_conversation(
                &project.id,
                CreateConversationRequest {
                    seed_from_conversation_id: Some(conv.clone()),
                    fork_after_message_id: after.map(str::to_owned),
                    ..CreateConversationRequest::default()
                },
            )
        };
        let first = fork(Some("a1")).unwrap_or_else(|e| panic!("{e}"));
        let copied = store
            .list_messages(&first.id)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            copied
                .iter()
                .map(|m| m.content.as_str())
                .collect::<Vec<_>>(),
            ["u1", ""]
        );
        assert_eq!(copied[0].prepared_message.as_deref(), Some("u1 in full"));
        assert_eq!(copied[1].skills, picked, "the copy keeps the turn's skills");
        let own = store.list_messages(&conv).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(own[1].skills, picked, "kept with the assistant message");
        assert!(own[0].skills.is_empty(), "not with the user's");
        assert!(own[3].skills.is_empty(), "a turn with none");
        let own = store.list_messages(&conv).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(own[0].prepared_message.as_deref(), Some("u1 in full"));
        assert_eq!(own[2].prepared_message, None, "a message the user wrote");
        assert!(
            copied.iter().all(|m| m.id != "u1" && m.id != "a1"),
            "fresh ids"
        );
        assert_eq!(
            copied[1].run_status,
            Some(RunStatus::Canceled),
            "a running turn is not running in the copy"
        );
        let all = fork(None).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(store.list_messages(&all.id).map(|m| m.len()).ok(), Some(4));
        let before = store.list_conversations(&project.id).map(|c| c.len()).ok();
        assert!(matches!(fork(Some("nope")), Err(StoreError::BadRequest(_))));
        assert_eq!(
            store.list_conversations(&project.id).map(|c| c.len()).ok(),
            before,
            "a failed fork leaves no conversation behind"
        );
        assert_eq!(
            store.list_messages(&conv).map(|m| m.len()).ok(),
            Some(4),
            "the source is untouched"
        );
    }

    #[test]
    fn delete_conversation_takes_its_messages_and_stays_in_its_project() {
        let tmp = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let store = Store::open(DataDir::new(tmp.path())).unwrap_or_else(|e| panic!("{e}"));
        let new_project = || {
            store
                .create_project(CreateProjectRequest {
                    name: "p".into(),
                    ..CreateProjectRequest::default()
                })
                .unwrap_or_else(|e| panic!("{e}"))
        };
        let (project, conv) = new_project();
        let (other, _) = new_project();
        store
            .begin_turn(&NewTurn {
                prepared_message: None,
                conversation_id: &conv,
                user_message_id: "u1",
                assistant_message_id: "a1",
                content: "hi",
                attachments: &[],
                agent_id: "claude",
                run_id: "r1",
                skills: &[],
            })
            .unwrap_or_else(|e| panic!("{e}"));
        let second = store
            .create_conversation(&project.id, CreateConversationRequest::default())
            .unwrap_or_else(|e| panic!("{e}"));
        assert!(matches!(
            store.delete_conversation(&other.id, &conv),
            Err(StoreError::ConversationNotFound)
        ));
        let left = store
            .delete_conversation(&project.id, &conv)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            left.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
            [second.id.as_str()]
        );
        assert_eq!(store.list_messages(&conv).map(|m| m.len()).ok(), Some(0));
        assert!(matches!(
            store.delete_conversation(&project.id, &conv),
            Err(StoreError::ConversationNotFound)
        ));
    }

    #[test]
    fn turn_batches_fold_into_events_json() {
        let tmp = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let store = Store::open(DataDir::new(tmp.path())).unwrap_or_else(|e| panic!("{e}"));
        let (project, conv) = store
            .create_project(CreateProjectRequest {
                name: "p".into(),
                ..CreateProjectRequest::default()
            })
            .unwrap_or_else(|e| panic!("{e}"));
        store
            .begin_turn(&NewTurn {
                prepared_message: None,
                conversation_id: &conv,
                user_message_id: "u1",
                assistant_message_id: "a1",
                content: "hi",
                attachments: &[],
                agent_id: "claude",
                run_id: "r1",
                skills: &[],
            })
            .unwrap_or_else(|e| panic!("{e}"));
        store
            .append_event_batch(
                "a1",
                "r1",
                0,
                &[json!({"type":"text_delta","delta":"he"})],
                3,
            )
            .unwrap_or_else(|e| panic!("{e}"));
        store
            .append_event_batch(
                "a1",
                "r1",
                1,
                &[json!({"type":"text_delta","delta":"llo"})],
                5,
            )
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(store.fail_interrupted_messages().unwrap_or(0), 1);
        let messages = store.list_messages(&conv).unwrap_or_default();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[1].run_status, Some(RunStatus::Failed));
        // The cause goes with the turn (QA-030): the chat tells "Contour
        // closed" apart from an agent error without the run's log.
        // The two deltas as one: the text the turn showed (#444).
        assert_eq!(messages[1].events.len(), 2);
        assert_eq!(
            messages[1].events[0],
            json!({"type":"text_delta","delta":"hello"})
        );
        assert_eq!(messages[1].events[1]["type"], "error");
        assert_eq!(
            messages[1].events[1]["code"],
            od_contracts::DAEMON_RESTART_CODE
        );
        assert_eq!(messages[1].last_run_event_id, Some(5));
        assert_eq!(
            store
                .latest_completed_assistant_id(&conv)
                .unwrap_or_default(),
            None
        );
        assert_eq!(
            store
                .list_conversations(&project.id)
                .unwrap_or_default()
                .len(),
            1
        );

        // Ids are never reused, and a message stays in its conversation.
        let again = store.begin_turn(&NewTurn {
            prepared_message: None,
            conversation_id: &conv,
            user_message_id: "u2",
            assistant_message_id: "a1",
            content: "x",
            attachments: &[],
            agent_id: "claude",
            run_id: "r2",
            skills: &[],
        });
        assert!(matches!(again, Err(StoreError::BadRequest(_))));
        assert_eq!(store.list_messages(&conv).unwrap_or_default().len(), 2);
        let other = store
            .create_conversation(&project.id, CreateConversationRequest::default())
            .unwrap_or_else(|e| panic!("{e}"));
        let moved = store.upsert_message(&other.id, "u1", MessageRole::User, "hijack", None);
        assert!(matches!(moved, Err(StoreError::BadRequest(_))));
    }

    #[test]
    fn a_dead_run_hands_its_comments_back_and_mode_changes_stick() {
        use od_contracts::{CommentStatus, CreateCommentRequest, UpdateConversationRequest};
        let tmp = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let store = Store::open(DataDir::new(tmp.path())).unwrap_or_else(|e| panic!("{e}"));
        let (project, conv) = store
            .create_project(CreateProjectRequest {
                name: "p".into(),
                ..CreateProjectRequest::default()
            })
            .unwrap_or_else(|e| panic!("{e}"));
        let comment = |status| {
            store
                .create_comment(
                    &project.id,
                    &conv,
                    CreateCommentRequest {
                        file_path: "index.html".into(),
                        element_id: String::new(),
                        selector: "h1".into(),
                        label: String::new(),
                        text: String::new(),
                        position: od_contracts::CommentRect::default(),
                        html_hint: String::new(),
                        slide_index: None,
                        note: "bigger".into(),
                        status: Some(status),
                        attachments: Vec::new(),
                        page_tag: None,
                    },
                )
                .unwrap_or_else(|e| panic!("{e}"))
        };
        let applying = comment(CommentStatus::Applying);
        let resolved = comment(CommentStatus::Resolved);
        store
            .begin_turn(&NewTurn {
                prepared_message: None,
                conversation_id: &conv,
                user_message_id: "u1",
                assistant_message_id: "a1",
                content: "fix it",
                attachments: &[],
                agent_id: "claude",
                run_id: "r1",
                skills: &[],
            })
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(store.fail_interrupted_messages().ok(), Some(1));
        let status = |id: &str| {
            store
                .list_comments(&project.id, &conv)
                .unwrap_or_default()
                .into_iter()
                .find(|c| c.id == id)
                .map(|c| c.status)
        };
        assert_eq!(status(&applying.id), Some(CommentStatus::Attached));
        assert_eq!(status(&resolved.id), Some(CommentStatus::Resolved));

        let changed = store
            .update_conversation(
                &project.id,
                &conv,
                UpdateConversationRequest {
                    session_mode: Some(SessionMode::Plan),
                    title: Some("  Plan  ".into()),
                },
            )
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(changed.title.as_deref(), Some("Plan"));
        let read = store
            .get_conversation(&project.id, &conv)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(read.session_mode, SessionMode::Plan);
        assert!(matches!(
            store.update_conversation(&project.id, "nope", UpdateConversationRequest::default()),
            Err(StoreError::ConversationNotFound)
        ));
    }

    /// What the chat shows from events: runs of the same delta joined,
    /// spans read from `content`, everything else as it is.
    fn shown(events: &[Value], content: &str) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        for e in expand_text_spans(events.to_vec(), content) {
            let kind = e["type"].as_str().unwrap_or_default().to_owned();
            match (kind.as_str(), out.last_mut()) {
                ("text_delta" | "thinking_delta", Some((last, text))) if *last == kind => {
                    text.push_str(e["delta"].as_str().unwrap_or_default());
                }
                ("text_delta" | "thinking_delta", _) => {
                    out.push((kind, e["delta"].as_str().unwrap_or_default().to_owned()));
                }
                _ => out.push((kind, e.to_string())),
            }
        }
        out
    }

    fn text(t: &str) -> Value {
        json!({"type": "text_delta", "delta": t})
    }

    /// Each case: what the chat shows is the same, compacted or not; the
    /// text `content` holds is stored only as spans (#444).
    #[test]
    fn compacted_events_show_the_same_turn() {
        let tool = json!({"type": "tool_use", "id": "t1", "name": "Write", "input": {}});
        let think = |t: &str| json!({"type": "thinking_delta", "delta": t});
        let next = "<od-next key=\"k1\" value=\"Add a page\"/>";
        let cases: Vec<(&str, Vec<Value>, String, usize)> = vec![
            // (name, events, content, text bytes left as text_delta)
            (
                "all held",
                vec![text("Hel"), text("lo"), tool.clone(), text(" done")],
                "Hello done".into(),
                0,
            ),
            (
                "a mark at the end",
                vec![text("Done."), text(next)],
                "Done.".into(),
                next.len(),
            ),
            (
                "a mark in the middle",
                vec![text("A"), text(next), tool.clone(), text("B")],
                "AB".into(),
                next.len() + 1,
            ),
            (
                "a retried attempt",
                vec![text("first try"), tool.clone(), text("Hi")],
                "Hi".into(),
                "first try".len() + 2,
            ),
            (
                "no content yet",
                vec![text("he"), text("llo")],
                String::new(),
                5,
            ),
            (
                "thinking between",
                vec![think("a"), think("b"), text("x"), think("c"), text("y")],
                "xy".into(),
                0,
            ),
            (
                "a multibyte split",
                vec![text("Xin chà"), text("o")],
                "Xin chào bạn".into(),
                0,
            ),
            (
                "content differs mid-char",
                vec![text("chà")],
                "chá".into(),
                "à".len(),
            ),
        ];
        for (name, events, content, literal) in cases {
            let compact = compact_events(events.clone(), &content);
            assert_eq!(
                shown(&compact, &content),
                shown(&events, &content),
                "{name}"
            );
            let left: usize = compact
                .iter()
                .filter_map(|e| delta_of(e, "text_delta"))
                .map(str::len)
                .sum();
            assert_eq!(left, literal, "{name}: {compact:?}");
            assert_eq!(
                compact_events(compact.clone(), &content),
                compact,
                "{name}: compact twice"
            );
        }
    }

    /// Not every `text_delta` shape is ours to fold: one with another key
    /// (`text`) or a field more stays as it is.
    #[test]
    fn only_plain_deltas_are_folded() {
        let odd = [
            json!({"type": "text_delta", "text": "a"}),
            json!({"type": "text_delta", "delta": "b", "id": 1}),
            json!({"type": "text_delta", "delta": 3}),
        ];
        assert_eq!(compact_events(odd.to_vec(), "ab"), odd.to_vec());
    }

    /// A turn of 20 000 chunks of 1 KB (#444): stored and listed about once
    /// its size, not twice.
    #[test]
    fn a_long_turn_is_stored_and_listed_once() {
        let tmp = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let store = Store::open(DataDir::new(tmp.path())).unwrap_or_else(|e| panic!("{e}"));
        let (_, conv) = store
            .create_project(CreateProjectRequest {
                name: "p".into(),
                ..CreateProjectRequest::default()
            })
            .unwrap_or_else(|e| panic!("{e}"));
        store
            .begin_turn(&NewTurn {
                prepared_message: None,
                conversation_id: &conv,
                user_message_id: "u1",
                assistant_message_id: "a1",
                content: "long",
                attachments: &[],
                agent_id: "claude",
                run_id: "r1",
                skills: &[],
            })
            .unwrap_or_else(|e| panic!("{e}"));
        let chunk = "x".repeat(1023) + "\n";
        let mut content = String::new();
        for seq in 0..20 {
            let batch: Vec<Value> = (0..1000)
                .map(|i| {
                    if i == 500 {
                        json!({"type": "tool_use", "id": format!("t{seq}"), "name": "Read", "input": {}})
                    } else {
                        content.push_str(&chunk);
                        text(&chunk)
                    }
                })
                .collect();
            store
                .append_event_batch("a1", "r1", seq, &batch, 0)
                .unwrap_or_else(|e| panic!("{e}"));
        }
        store
            .finish_assistant_message("a1", &content, RunStatus::Succeeded, 0)
            .unwrap_or_else(|e| panic!("{e}"));
        let messages = store.list_messages(&conv).unwrap_or_default();
        let listed = serde_json::to_vec(&messages).map(|v| v.len()).unwrap_or(0);
        let stored: usize = store
            .with_conn(|c| {
                Ok(c.query_row(
                    "SELECT length(events_json) FROM messages WHERE id = 'a1'",
                    [],
                    |r| r.get::<_, i64>(0),
                )?)
            })
            .map_or(usize::MAX, |n| usize::try_from(n).unwrap_or(usize::MAX));
        eprintln!(
            "content {} B, events_json {stored} B, messages answer {listed} B",
            content.len()
        );
        assert!(stored < 10_000, "events_json {stored} B");
        assert!(listed < content.len() + content.len() / 10, "{listed} B");
        assert_eq!(
            messages[1].events.len(),
            41,
            "spans with the 20 tool calls between"
        );
    }

    /// A message stored before #444 (every delta and the content) opens the
    /// same and goes out compact.
    #[test]
    fn a_message_stored_with_every_delta_is_listed_compact() {
        let tmp = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let store = Store::open(DataDir::new(tmp.path())).unwrap_or_else(|e| panic!("{e}"));
        let (_, conv) = store
            .create_project(CreateProjectRequest {
                name: "p".into(),
                ..CreateProjectRequest::default()
            })
            .unwrap_or_else(|e| panic!("{e}"));
        store
            .begin_turn(&NewTurn {
                prepared_message: None,
                conversation_id: &conv,
                user_message_id: "u1",
                assistant_message_id: "a1",
                content: "hi",
                attachments: &[],
                agent_id: "claude",
                run_id: "r1",
                skills: &[],
            })
            .unwrap_or_else(|e| panic!("{e}"));
        let old: Vec<Value> = (0..100).map(|i| text(&format!("{i},"))).collect();
        let content: String = (0..100).map(|i| format!("{i},")).collect();
        let raw = serde_json::to_string(&old).unwrap_or_default();
        store
            .with_conn(|c| {
                c.execute(
                    "UPDATE messages SET content = ?2, events_json = ?3, run_status = 'succeeded' WHERE id = ?1",
                    rusqlite::params!["a1", content, raw],
                )?;
                Ok(())
            })
            .unwrap_or_else(|e| panic!("{e}"));
        let listed = store.list_messages(&conv).unwrap_or_default();
        assert_eq!(
            listed[1].events,
            [json!({"type": od_contracts::STORED_TEXT_SPAN, "bytes": content.len()})]
        );
        assert_eq!(shown(&listed[1].events, &content), shown(&old, &content));
        let one = store.get_message("a1").unwrap_or_default();
        assert_eq!(one.map(|m| m.events), Some(listed[1].events.clone()));
    }

    /// A keep turn's row (#602): one per keep in a conversation, read back
    /// with what it kept and no run status; asked again it answers the row
    /// there. It is never the resume key (`latest_completed_assistant_id`),
    /// a fork copies it, and no client makes one through `upsert_message`
    /// nor for a run that is not a keep's.
    #[test]
    fn a_keep_row_is_one_per_keep_and_never_an_agents_turn() {
        let tmp = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let store = Store::open(DataDir::new(tmp.path())).unwrap_or_else(|e| panic!("{e}"));
        let (project, conv) = store
            .create_project(CreateProjectRequest {
                name: "p".into(),
                ..CreateProjectRequest::default()
            })
            .unwrap_or_else(|e| panic!("{e}"));
        store
            .begin_turn(&NewTurn {
                prepared_message: None,
                conversation_id: &conv,
                user_message_id: "u1",
                assistant_message_id: "a1",
                content: "go",
                attachments: &[],
                agent_id: "claude",
                run_id: "r1",
                skills: &[],
            })
            .unwrap_or_else(|e| panic!("{e}"));
        store
            .finish_assistant_message("a1", "done", RunStatus::Succeeded, 1)
            .unwrap_or_else(|e| panic!("{e}"));
        let kept = MessageKeep {
            run_id: "r1".into(),
            side: od_contracts::TurnSide::Before,
            written: 2,
            left: 1,
        };
        let row = store
            .add_keep_message(&conv, "keep-abc", "Kept", &kept)
            .unwrap_or_else(|e| panic!("{e}"));
        let again = store
            .add_keep_message(&conv, "keep-abc", "Kept again", &kept)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(again, row, "asked again: the same row");
        let listed = store.list_messages(&conv).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(listed.len(), 3);
        let last = &listed[2];
        assert_eq!(*last, row);
        assert_eq!(last.role, MessageRole::Keep);
        assert_eq!(last.run_id.as_deref(), Some("keep-abc"));
        assert_eq!(last.run_status, None);
        assert_eq!(last.content, "Kept");
        assert_eq!(last.keep.as_ref(), Some(&kept));
        assert!(listed[..2].iter().all(|m| m.keep.is_none()));
        assert_eq!(
            store.latest_completed_assistant_id(&conv).ok().flatten(),
            Some("a1".to_owned()),
            "the agent's session still resumes from its own turn"
        );
        assert_eq!(
            store.conversations_of_run("keep-abc").ok(),
            Some(vec![conv.clone()])
        );
        let fork = store
            .create_conversation(
                &project.id,
                CreateConversationRequest {
                    seed_from_conversation_id: Some(conv.clone()),
                    ..CreateConversationRequest::default()
                },
            )
            .unwrap_or_else(|e| panic!("{e}"));
        let copied = store
            .list_messages(&fork.id)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(copied[2].role, MessageRole::Keep);
        assert_eq!(copied[2].keep.as_ref(), Some(&kept), "a fork copies it");
        assert_eq!(
            store.conversations_of_run("keep-abc").ok(),
            Some(vec![conv.clone(), fork.id.clone()]),
            "both hold it"
        );
        assert!(matches!(
            store.upsert_message(&conv, "k2", MessageRole::Keep, "x", None),
            Err(StoreError::BadRequest(_))
        ));
        assert!(matches!(
            store.add_keep_message(&conv, "r1", "x", &kept),
            Err(StoreError::BadRequest(_))
        ));
        assert!(matches!(
            store.add_keep_message("nope", "keep-abc", "x", &kept),
            Err(StoreError::ConversationNotFound)
        ));
        assert_eq!(store.list_messages(&conv).map(|m| m.len()).ok(), Some(3));
    }
}
