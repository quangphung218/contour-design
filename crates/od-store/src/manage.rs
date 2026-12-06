//! Project management queries (Projects page, spec 1.1): search over
//! projects, conversations and messages, and "recently viewed".
//!
//! The view table is created idempotently on every open instead of through
//! a numbered migration, like project memory, so this track's schema never
//! fights another track's `user_version` bump.

use crate::error::{Result, StoreError};
use crate::paths::is_safe_id;
use crate::store::Store;
use od_contracts::text_fold;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use std::collections::BTreeMap;

const SCHEMA: &str = r"
CREATE TABLE IF NOT EXISTS project_views (
  project_id TEXT PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
  viewed_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS global_memories (
  id TEXT PRIMARY KEY,
  kind TEXT NOT NULL,
  text TEXT NOT NULL,
  created_at INTEGER NOT NULL
);
";

/// Kinds of global memory, as the original's memory types.
pub const MEMORY_KINDS: [&str; 6] = [
    "user",
    "feedback",
    "project",
    "reference",
    "profile",
    "rule",
];
/// Longest global memory entry (characters).
pub const MAX_GLOBAL_MEMORY_CHARS: usize = 1000;
/// Most global entries kept.
pub const MAX_GLOBAL_MEMORIES: usize = 100;

/// A fact every project's prompt carries (Settings ▸ Memory).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GlobalMemory {
    pub id: String,
    pub kind: String,
    pub text: String,
    pub created_at: i64,
}

/// Most hits a search returns.
pub const MAX_SEARCH_HITS: usize = 50;
/// Characters of context kept on each side of a message match.
const SNIPPET_CONTEXT: usize = 60;

/// Creates the view table when missing. Safe to run on every open.
///
/// # Errors
/// SQLite errors.
pub(crate) fn ensure_schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(SCHEMA)
}

/// What a search hit points at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum HitKind {
    Project,
    Conversation,
    Message,
}

/// One search result, best first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    pub kind: HitKind,
    pub project_id: String,
    pub project_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conversation_id: Option<String>,
    /// Conversation title, when the hit is in a conversation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The matching text around the query, for message hits.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snippet: Option<String>,
    pub updated_at: i64,
}

/// Adds the SQL function `od_contains(text, needle)` to `conn`: whether
/// `text`, folded ([`text_fold::fold`]: lower case, no diacritics), holds
/// `needle`, folded already; `NULL` text holds nothing. Every connection
/// the store opens has it. It reads the text where SQLite holds it and
/// folds into one buffer, as a search runs it on every message.
///
/// # Errors
/// SQLite errors.
pub fn register_fold(conn: &Connection) -> rusqlite::Result<()> {
    use rusqlite::functions::FunctionFlags;
    use rusqlite::types::ValueRef;
    let buf = std::cell::RefCell::new(String::new());
    conn.create_scalar_function(
        "od_contains",
        2,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        move |ctx| {
            let needle = ctx.get_raw(1).as_str().unwrap_or_default();
            Ok(match ctx.get_raw(0) {
                ValueRef::Text(t) => {
                    let text = std::str::from_utf8(t).unwrap_or_default();
                    text_fold::holds_folded(text, needle, &mut buf.borrow_mut())
                }
                _ => false,
            })
        },
    )
}

/// `text` cut to the first match of `query` with some context, case and
/// diacritics aside as [`Store::search`] matches, on character boundaries,
/// newlines folded to spaces. A match in text typed with combining marks
/// (NFD) is found where it is: positions map back from the folded text.
#[must_use]
pub fn snippet(text: &str, query: &str) -> String {
    let flat: String = text
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .collect();
    let chars: Vec<char> = flat.chars().collect();
    let folded = text_fold::fold_indexed(&flat);
    let hay: Vec<char> = folded.iter().map(|(c, _)| *c).collect();
    let needle: Vec<char> = text_fold::fold(query).chars().collect();
    // The match as chars of `flat`: from the char its first folded char
    // came from to the one after its last.
    let (at, to) = (!needle.is_empty())
        .then(|| {
            hay.windows(needle.len())
                .position(|w| w == needle.as_slice())
        })
        .flatten()
        .map_or((0, 0), |p| {
            (folded[p].1, folded[p + needle.len() - 1].1 + 1)
        });
    let start = at.saturating_sub(SNIPPET_CONTEXT);
    let end = (to + SNIPPET_CONTEXT).min(chars.len());
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.extend(&chars[start..end]);
    if end < chars.len() {
        out.push('…');
    }
    out.trim().to_owned()
}

/// A project's latest run as the message history records it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredRunStatus {
    pub project_id: String,
    /// `running`, `succeeded`, `failed` or `canceled`.
    pub status: String,
    pub run_id: Option<String>,
    pub at: i64,
    /// The newest message of the project is an assistant turn asking a
    /// `<question-form>` that nobody answered yet.
    pub awaiting_input: bool,
    /// The run succeeded but left work: an unfinished todo in its last
    /// plan, or it stopped at the token limit.
    pub incomplete: bool,
}

/// Whether a run's events end with work left (the original's
/// `endedWithUnfinishedWork`): an open todo in its last plan, or a stop at
/// the token limit.
#[must_use]
pub fn unfinished(events: &[serde_json::Value]) -> bool {
    crate::leftover::Leftover::of_values(events).any()
}

/// Each conversation's latest run, by end, start, then creation time, then
/// id: `idx_messages_runs` holds every column read (#522).
const LATEST_RUN: &str = "SELECT run_status, run_id, COALESCE(ended_at, started_at, created_at), \
     id, run_incomplete FROM messages WHERE conversation_id = ?1 AND run_status IS NOT NULL \
     ORDER BY COALESCE(ended_at, started_at, created_at) DESC, id DESC LIMIT 1";

/// Each conversation's newest message: `idx_messages_newest` holds every
/// column read (#522).
const NEWEST_MESSAGE: &str = "SELECT created_at, position, role, rowid FROM messages \
     WHERE conversation_id = ?1 ORDER BY created_at DESC, position DESC LIMIT 1";

fn asks_question(content: &str) -> bool {
    content.contains("<question-form") || content.contains("<ask-question")
}

/// Whether the turn `message_id`, which ended before
/// `messages.run_incomplete`, left work: its stored events, inline and
/// batched, read for that alone.
fn stored_leftover(conn: &Connection, message_id: &str) -> Result<bool> {
    #[cfg(test)]
    tests::EVENTS_READ.with(|n| n.set(n.get() + 1));
    let mut events_of = conn.prepare_cached(
        "SELECT events_json FROM messages WHERE id = ?1 \
         UNION ALL SELECT events_json FROM message_event_batches WHERE message_id = ?1",
    )?;
    let chunks = events_of
        .query_map([message_id], |r| r.get::<_, Option<String>>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(crate::leftover::stored_events_unfinished(
        chunks.iter().flatten().map(String::as_str),
    ))
}

impl Store {
    /// Projects whose name matches, then conversations by title, then
    /// messages by content; newest first within each kind, at most
    /// [`MAX_SEARCH_HITS`]. Case and diacritics aside on both sides, in
    /// any script (SQLite's `LIKE` folds only ASCII case): both go through
    /// `od_contains` ([`register_fold`]), so "ngan hang" and
    /// "NGÂN HÀNG" find "ngân hàng" (#448).
    ///
    /// # Errors
    /// SQLite errors.
    pub fn search(&self, query: &str) -> Result<Vec<SearchHit>> {
        let query = query.trim();
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let needle = text_fold::fold(query);
        let limit = i64::try_from(MAX_SEARCH_HITS).unwrap_or(i64::MAX);
        self.with_conn(|conn| {
            let mut hits = Vec::new();
            let mut stmt = conn.prepare(
                "SELECT id, name, updated_at FROM projects WHERE od_contains(name, ?1) \
                 ORDER BY updated_at DESC LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![needle, limit], |r| {
                Ok(SearchHit {
                    kind: HitKind::Project,
                    project_id: r.get(0)?,
                    project_name: r.get(1)?,
                    conversation_id: None,
                    title: None,
                    snippet: None,
                    updated_at: r.get(2)?,
                })
            })?;
            hits.extend(rows.collect::<rusqlite::Result<Vec<_>>>()?);

            let mut stmt = conn.prepare(
                "SELECT c.id, c.title, c.updated_at, p.id, p.name FROM conversations c \
                 JOIN projects p ON p.id = c.project_id \
                 WHERE od_contains(c.title, ?1) ORDER BY c.updated_at DESC LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![needle, limit], |r| {
                Ok(SearchHit {
                    kind: HitKind::Conversation,
                    conversation_id: Some(r.get(0)?),
                    title: r.get(1)?,
                    updated_at: r.get(2)?,
                    project_id: r.get(3)?,
                    project_name: r.get(4)?,
                    snippet: None,
                })
            })?;
            hits.extend(rows.collect::<rusqlite::Result<Vec<_>>>()?);

            // One hit per conversation: its newest matching message.
            let mut stmt = conn.prepare(
                "SELECT m.content, MAX(m.created_at), c.id, c.title, p.id, p.name \
                 FROM messages m JOIN conversations c ON c.id = m.conversation_id \
                 JOIN projects p ON p.id = c.project_id \
                 WHERE od_contains(m.content, ?1) \
                 GROUP BY c.id ORDER BY MAX(m.created_at) DESC LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![needle, limit], |r| {
                let content: String = r.get(0)?;
                Ok(SearchHit {
                    kind: HitKind::Message,
                    snippet: Some(snippet(&content, query)),
                    updated_at: r.get(1)?,
                    conversation_id: Some(r.get(2)?),
                    title: r.get(3)?,
                    project_id: r.get(4)?,
                    project_name: r.get(5)?,
                })
            })?;
            hits.extend(rows.collect::<rusqlite::Result<Vec<_>>>()?);
            hits.truncate(MAX_SEARCH_HITS);
            Ok(hits)
        })
    }

    /// Every project's latest run (by end, start, then creation time, then
    /// message id) from the persisted messages; projects without a run are
    /// absent. Read a conversation at a time from two indexes, not the
    /// messages (#522): whether a run left work is its `run_incomplete`; a
    /// turn that ended before that column is read from its events once
    /// (`Store::leftover_read`).
    ///
    /// # Errors
    /// SQLite errors.
    pub fn stored_run_statuses(&self) -> Result<Vec<StoredRunStatus>> {
        self.with_conn(|conn| {
            let mut conversations = conn.prepare("SELECT id, project_id FROM conversations")?;
            let conversations = conversations
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let mut latest_run = conn.prepare_cached(LATEST_RUN)?;
            let mut newest_message = conn.prepare_cached(NEWEST_MESSAGE)?;
            // Per project: the latest run (status, its message id, its
            // `run_incomplete`) and the newest message (created, position,
            // role, rowid). The greatest key wins, as the last row of one
            // query sorted over the whole table did.
            let mut latest: BTreeMap<String, (StoredRunStatus, String, Option<bool>)> =
                BTreeMap::new();
            let mut newest: BTreeMap<String, (i64, i64, String, i64)> = BTreeMap::new();
            for (conversation, project) in conversations {
                let run = latest_run
                    .query_row([&conversation], |r| {
                        Ok((
                            StoredRunStatus {
                                project_id: project.clone(),
                                status: r.get(0)?,
                                run_id: r.get(1)?,
                                at: r.get(2)?,
                                awaiting_input: false,
                                incomplete: false,
                            },
                            r.get::<_, String>(3)?,
                            r.get::<_, Option<bool>>(4)?,
                        ))
                    })
                    .optional()?;
                if let Some(run) = run {
                    match latest.get(&project) {
                        Some(kept) if (kept.0.at, &kept.1) >= (run.0.at, &run.1) => {}
                        _ => {
                            latest.insert(project.clone(), run);
                        }
                    }
                }
                let message = newest_message
                    .query_row([&conversation], |r| {
                        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                    })
                    .optional()?;
                if let Some(message) = message {
                    match newest.get(&project) {
                        Some(kept) if (kept.0, kept.1) >= (message.0, message.1) => {}
                        _ => {
                            newest.insert(project, message);
                        }
                    }
                }
            }
            let mut read = self
                .leftover_read
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut kept = std::collections::HashMap::new();
            let mut content_of =
                conn.prepare_cached("SELECT content FROM messages WHERE rowid = ?1")?;
            let mut statuses = Vec::with_capacity(latest.len());
            for (project, (mut status, message_id, incomplete)) in latest {
                if status.status == "succeeded" {
                    status.incomplete = match incomplete {
                        Some(left) => left,
                        None => {
                            let left = match read.get(&message_id) {
                                Some(&left) => left,
                                None => stored_leftover(conn, &message_id)?,
                            };
                            kept.insert(message_id, left);
                            left
                        }
                    };
                    status.awaiting_input = match newest.get(&project) {
                        Some((_, _, role, rowid)) if role == "assistant" => {
                            let content: String = content_of.query_row([rowid], |r| r.get(0))?;
                            asks_question(&content)
                        }
                        _ => false,
                    };
                }
                statuses.push(status);
            }
            *read = kept;
            Ok(statuses)
        })
    }

    /// Global memory, oldest first.
    ///
    /// # Errors
    /// SQLite errors.
    pub fn list_global_memory(&self) -> Result<Vec<GlobalMemory>> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, kind, text, created_at FROM global_memories ORDER BY created_at, id",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok(GlobalMemory {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    text: r.get(2)?,
                    created_at: r.get(3)?,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    /// Adds a global memory entry.
    ///
    /// # Errors
    /// [`StoreError::BadRequest`] for an empty text, an unknown kind or a
    /// full list; SQLite errors.
    pub fn add_global_memory(&self, kind: &str, text: &str) -> Result<GlobalMemory> {
        let text = text.trim();
        if text.is_empty() || text.chars().count() > MAX_GLOBAL_MEMORY_CHARS {
            return Err(StoreError::BadRequest(format!(
                "text must be 1–{MAX_GLOBAL_MEMORY_CHARS} characters"
            )));
        }
        if !MEMORY_KINDS.contains(&kind) {
            return Err(StoreError::BadRequest(format!(
                "kind must be one of {}",
                MEMORY_KINDS.join(", ")
            )));
        }
        let entry = GlobalMemory {
            id: crate::store::new_id(),
            kind: kind.to_owned(),
            text: text.to_owned(),
            created_at: crate::now_ms(),
        };
        self.with_conn(|conn| {
            let count: i64 =
                conn.query_row("SELECT COUNT(*) FROM global_memories", [], |r| r.get(0))?;
            if usize::try_from(count).unwrap_or(usize::MAX) >= MAX_GLOBAL_MEMORIES {
                return Err(StoreError::BadRequest(format!(
                    "at most {MAX_GLOBAL_MEMORIES} memories; delete one first"
                )));
            }
            conn.execute(
                "INSERT INTO global_memories (id, kind, text, created_at) VALUES (?1, ?2, ?3, ?4)",
                params![entry.id, entry.kind, entry.text, entry.created_at],
            )?;
            Ok(())
        })?;
        Ok(entry)
    }

    /// Returns whether the entry existed.
    ///
    /// # Errors
    /// SQLite errors.
    pub fn delete_global_memory(&self, id: &str) -> Result<bool> {
        self.with_conn(|conn| {
            Ok(conn.execute("DELETE FROM global_memories WHERE id = ?1", [id])? > 0)
        })
    }

    /// Records that the project was opened now.
    ///
    /// # Errors
    /// [`StoreError::ProjectNotFound`] or SQLite errors.
    pub fn mark_viewed(&self, project_id: &str) -> Result<i64> {
        if !is_safe_id(project_id) {
            return Err(StoreError::ProjectNotFound);
        }
        let now = crate::now_ms();
        self.with_conn(|conn| {
            let changed = conn.execute(
                "INSERT INTO project_views (project_id, viewed_at) \
                 SELECT id, ?2 FROM projects WHERE id = ?1 \
                 ON CONFLICT(project_id) DO UPDATE SET viewed_at = excluded.viewed_at",
                params![project_id, now],
            )?;
            if changed == 0 {
                return Err(StoreError::ProjectNotFound);
            }
            Ok(now)
        })
    }

    /// `(project id, viewed at)`, most recent first.
    ///
    /// # Errors
    /// SQLite errors.
    pub fn recently_viewed(&self, limit: usize) -> Result<Vec<(String, i64)>> {
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT project_id, viewed_at FROM project_views \
                 ORDER BY viewed_at DESC LIMIT ?1",
            )?;
            let rows = stmt.query_map([limit], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        /// How many times this thread read a turn's stored events.
        pub(super) static EVENTS_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// Both status queries read one index range a conversation: no scan
    /// of the messages, no sort, no row read (#522).
    #[test]
    fn the_status_queries_read_an_index_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(crate::DataDir::new(tmp.path())).unwrap();
        for (sql, index) in [
            (LATEST_RUN, "idx_messages_runs"),
            (NEWEST_MESSAGE, "idx_messages_newest"),
        ] {
            let plan: Vec<String> = store
                .with_conn(|conn| {
                    let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
                    Ok(stmt
                        .query_map(["c"], |r| r.get::<_, String>(3))?
                        .collect::<rusqlite::Result<_>>()?)
                })
                .unwrap();
            assert_eq!(
                plan,
                [format!(
                    "SEARCH messages USING COVERING INDEX {index} (conversation_id=?)"
                )],
                "{sql}"
            );
        }
    }

    /// A turn that ended before `run_incomplete` has its events read once:
    /// the next poll answers the same from memory, and no poll writes.
    #[test]
    fn a_turn_from_before_the_column_is_read_once_and_nothing_written() {
        use od_contracts::RunStatus;
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(crate::DataDir::new(tmp.path())).unwrap();
        let (project, conversation) = store
            .create_project(od_contracts::CreateProjectRequest {
                name: "p".to_owned(),
                ..od_contracts::CreateProjectRequest::default()
            })
            .unwrap();
        store
            .begin_turn(&crate::NewTurn {
                prepared_message: None,
                conversation_id: &conversation.clone(),
                user_message_id: "u",
                assistant_message_id: "a",
                content: "hi",
                attachments: &[],
                agent_id: "claude",
                run_id: "r",
                skills: &[],
            })
            .unwrap();
        let plan = serde_json::json!({"type": "tool_use", "name": "TodoWrite",
            "input": {"todos": [{"status": "pending"}]}});
        store.append_event_batch("a", "r", 0, &[plan], 1).unwrap();
        store
            .finish_assistant_message("a", "ok", RunStatus::Succeeded, 1)
            .unwrap();
        let changes = |s: &Store| s.with_conn(|c| Ok(c.total_changes())).unwrap();
        store
            .with_conn(|c| {
                c.execute(
                    "UPDATE messages SET run_incomplete = NULL WHERE id = 'a'",
                    [],
                )?;
                Ok(())
            })
            .unwrap();
        let before = changes(&store);
        let read = || EVENTS_READ.with(std::cell::Cell::get);
        let start = read();
        for _ in 0..3 {
            let statuses = store.stored_run_statuses().unwrap();
            assert_eq!(statuses.len(), 1);
            assert_eq!(statuses[0].project_id, project.id);
            assert!(statuses[0].incomplete);
        }
        assert_eq!(read() - start, 1, "events read once");
        assert_eq!(changes(&store), before, "a poll writes nothing");
        // A turn ended since has its column: its events are not read.
        store
            .with_conn(|c| {
                c.execute("UPDATE messages SET run_incomplete = 0 WHERE id = 'a'", [])?;
                Ok(())
            })
            .unwrap();
        assert!(!store.stored_run_statuses().unwrap()[0].incomplete);
        assert_eq!(read() - start, 1);
    }

    #[test]
    fn unfinished_work_is_open_todos_or_a_token_stop() {
        use serde_json::json;
        let plan = |statuses: &[&str]| {
            json!({"type": "tool_use", "name": "TodoWrite", "input": {"todos":
                statuses.iter().map(|s| json!({"content": "x", "status": s})).collect::<Vec<_>>()}})
        };
        assert!(!unfinished(&[]));
        assert!(unfinished(&[plan(&["completed", "in_progress"])]));
        assert!(!unfinished(&[
            plan(&["pending"]),
            plan(&["completed", "completed"])
        ]));
        assert!(unfinished(&[
            json!({"type": "usage", "stopReason": "max_tokens"})
        ]));
        assert!(!unfinished(&[
            json!({"type": "usage", "stopReason": "end_turn"})
        ]));
    }

    #[test]
    fn snippet_centres_on_the_match() {
        let long = format!("{} needle {}", "a".repeat(100), "b".repeat(100));
        let s = snippet(&long, "NEEDLE");
        assert!(s.starts_with('…') && s.ends_with('…'));
        assert!(s.contains("needle"));
        assert!(s.chars().count() <= 2 * SNIPPET_CONTEXT + 8);
        assert_eq!(snippet("short\ntext", "text"), "short text");
    }

    #[test]
    fn snippet_finds_a_match_in_decomposed_text() {
        use unicode_normalization::UnicodeNormalization as _;
        let long: String = format!("{} Ngân hàng số {}", "ầ".repeat(200), "b".repeat(100))
            .nfd()
            .collect();
        for q in ["ngan hang", "NGÂN HÀNG"] {
            let s = snippet(&long, q);
            let shown: String = s.nfc().collect();
            assert!(shown.contains("Ngân hàng số"), "{q}: {shown}");
            assert!(s.starts_with('…') && s.ends_with('…'), "{s}");
        }
    }
}
