//! `Store::stored_run_statuses` (#522): every project's latest run as the
//! Projects page shows it, read through indexes and the run's
//! `run_incomplete`, never its events, and the same as the query it
//! replaced in every state.

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use od_contracts::{CreateProjectRequest, MessageRole, RunStatus};
use od_store::manage::{StoredRunStatus, unfinished};
use od_store::{DataDir, NewTurn, Store, db};
use proptest::prelude::*;
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn open(dir: &std::path::Path) -> Store {
    Store::open(DataDir::new(dir)).unwrap()
}

fn project(store: &Store, name: &str) -> (String, String) {
    let (p, c) = store
        .create_project(CreateProjectRequest {
            name: name.to_owned(),
            ..CreateProjectRequest::default()
        })
        .unwrap();
    (p.id, c)
}

/// Another conversation of `project`.
fn conversation(store: &Store, project: &str) -> String {
    store
        .create_conversation(project, od_contracts::CreateConversationRequest::default())
        .unwrap()
        .id
}

/// A turn `id` in `conversation` that streamed `events` and ended as
/// `status` with `content`, or is still running (`None`).
fn turn(
    store: &Store,
    conversation: &str,
    id: &str,
    status: Option<RunStatus>,
    events: &[Value],
    content: &str,
) {
    let (user, assistant) = (format!("u{id}"), format!("a{id}"));
    store
        .begin_turn(&NewTurn {
            prepared_message: None,
            conversation_id: conversation,
            user_message_id: &user,
            assistant_message_id: &assistant,
            content: "hi",
            attachments: &[],
            agent_id: "claude",
            run_id: &format!("r{id}"),
            skills: &[],
        })
        .unwrap();
    if !events.is_empty() {
        store
            .append_event_batch(&assistant, &format!("r{id}"), 0, events, 1)
            .unwrap();
    }
    if let Some(status) = status {
        store
            .finish_assistant_message(&assistant, content, status, 1)
            .unwrap();
    }
}

fn plan(statuses: &[&str]) -> Value {
    json!({"type": "tool_use", "name": "TodoWrite", "input": {"todos":
        statuses.iter().map(|s| json!({"content": "x", "status": s})).collect::<Vec<_>>()}})
}

/// The query this replaced, kept as the oracle: every run of every
/// project sorted, each latest succeeded run's events parsed whole, each
/// project's newest message by a window over all messages.
fn statuses_before(conn: &Connection) -> Vec<StoredRunStatus> {
    let mut stmt = conn
        .prepare(
            "SELECT c.project_id, m.run_status, m.run_id, \
             COALESCE(m.ended_at, m.started_at, m.created_at) AS t, m.id \
             FROM messages m JOIN conversations c ON c.id = m.conversation_id \
             WHERE m.run_status IS NOT NULL ORDER BY t, m.id",
        )
        .unwrap();
    let mut latest: BTreeMap<String, (StoredRunStatus, String)> = BTreeMap::new();
    for row in stmt
        .query_map([], |r| {
            Ok((
                StoredRunStatus {
                    project_id: r.get(0)?,
                    status: r.get(1)?,
                    run_id: r.get(2)?,
                    at: r.get(3)?,
                    awaiting_input: false,
                    incomplete: false,
                },
                r.get::<_, String>(4)?,
            ))
        })
        .unwrap()
    {
        let row = row.unwrap();
        latest.insert(row.0.project_id.clone(), row);
    }
    let mut events_of = conn
        .prepare(
            "SELECT events_json FROM messages WHERE id = ?1 \
             UNION ALL SELECT events_json FROM message_event_batches WHERE message_id = ?1",
        )
        .unwrap();
    for (status, id) in latest.values_mut() {
        if status.status != "succeeded" {
            continue;
        }
        let mut events = Vec::new();
        for chunk in events_of
            .query_map([id.as_str()], |r| r.get::<_, Option<String>>(0))
            .unwrap()
        {
            if let Some(raw) = chunk.unwrap()
                && let Ok(Value::Array(list)) = serde_json::from_str(&raw)
            {
                events.extend(list);
            }
        }
        status.incomplete = unfinished(&events);
    }
    let mut stmt = conn
        .prepare(
            "SELECT project_id, role, content FROM ( \
               SELECT c.project_id, m.role, m.content, ROW_NUMBER() OVER ( \
                 PARTITION BY c.project_id ORDER BY m.created_at DESC, m.position DESC \
               ) AS rn FROM messages m JOIN conversations c ON c.id = m.conversation_id \
             ) WHERE rn = 1",
        )
        .unwrap();
    let newest: BTreeMap<String, bool> = stmt
        .query_map([], |r| {
            let content: String = r.get(2)?;
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)? == "assistant"
                    && (content.contains("<question-form") || content.contains("<ask-question")),
            ))
        })
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    latest
        .into_values()
        .map(|(mut s, _)| {
            s.awaiting_input = s.status == "succeeded" && newest.get(&s.project_id) == Some(&true);
            s
        })
        .collect()
}

fn before(store: &Store) -> Vec<StoredRunStatus> {
    store.with_conn(|conn| Ok(statuses_before(conn))).unwrap()
}

fn by_project(list: Vec<StoredRunStatus>) -> BTreeMap<String, StoredRunStatus> {
    list.into_iter()
        .map(|s| (s.project_id.clone(), s))
        .collect()
}

fn run_incomplete(store: &Store, message: &str) -> Option<bool> {
    store
        .with_conn(|conn| {
            Ok(conn.query_row(
                "SELECT run_incomplete FROM messages WHERE id = ?1",
                [message],
                |r| r.get(0),
            )?)
        })
        .unwrap()
}

/// Every state the Projects page tells apart, set up once, read as the
/// query before read it.
#[test]
fn every_state_reads_as_before() {
    let tmp = tempfile::tempdir().unwrap();
    let store = open(tmp.path());
    let ask = r#"Which one? <question-form id="q"></question-form>"#;
    let (idle, _) = project(&store, "idle");
    let (chat_only, c) = project(&store, "chat only");
    store
        .upsert_message(&c, "m1", MessageRole::User, "hello", None)
        .unwrap();
    let (running, c) = project(&store, "running");
    turn(&store, &c, "run", None, &[plan(&["pending"])], "");
    let (failed, c) = project(&store, "failed");
    turn(
        &store,
        &c,
        "fail",
        Some(RunStatus::Failed),
        &[plan(&["pending"])],
        "x",
    );
    let (canceled, c) = project(&store, "canceled");
    turn(&store, &c, "cancel", Some(RunStatus::Canceled), &[], "x");
    let (done, c) = project(&store, "done");
    turn(
        &store,
        &c,
        "done",
        Some(RunStatus::Succeeded),
        &[plan(&["completed"])],
        "ok",
    );
    let (todo, c) = project(&store, "open todo");
    turn(
        &store,
        &c,
        "todo",
        Some(RunStatus::Succeeded),
        &[plan(&["completed", "in_progress"])],
        "ok",
    );
    let (tokens, c) = project(&store, "max tokens");
    turn(
        &store,
        &c,
        "tokens",
        Some(RunStatus::Succeeded),
        &[json!({"type": "usage", "stopReason": "max_tokens"})],
        "ok",
    );
    let (asked, c) = project(&store, "asked");
    turn(&store, &c, "asked", Some(RunStatus::Succeeded), &[], ask);
    let (answered, c) = project(&store, "answered");
    turn(&store, &c, "answered", Some(RunStatus::Succeeded), &[], ask);
    store
        .upsert_message(&c, "reply", MessageRole::User, "the green one", None)
        .unwrap();
    // The newest message is in another conversation than the latest run.
    let (elsewhere, c) = project(&store, "asked elsewhere");
    turn(&store, &c, "first", Some(RunStatus::Succeeded), &[], "ok");
    let c2 = conversation(&store, &elsewhere);
    store
        .upsert_message(&c2, "m-asks", MessageRole::Assistant, ask, None)
        .unwrap();
    // Made in the same millisecond as the turn, it would tie on
    // `created_at` and lose on `position` (0 < 1): newer by hand.
    store
        .with_conn(|conn| {
            conn.execute(
                "UPDATE messages SET created_at = \
                 (SELECT MAX(created_at) FROM messages) + 1000 WHERE id = 'm-asks'",
                [],
            )?;
            Ok(())
        })
        .unwrap();

    let now = by_project(store.stored_run_statuses().unwrap());
    assert_eq!(now, by_project(before(&store)));
    let value = |p: &str| {
        now.get(p).map(|s| {
            if s.awaiting_input {
                "awaiting_input".to_owned()
            } else if s.incomplete {
                "incomplete".to_owned()
            } else {
                s.status.clone()
            }
        })
    };
    assert_eq!(value(&idle), None);
    assert_eq!(value(&chat_only), None);
    assert_eq!(value(&running).as_deref(), Some("running"));
    assert_eq!(value(&failed).as_deref(), Some("failed"));
    assert_eq!(value(&canceled).as_deref(), Some("canceled"));
    assert_eq!(value(&done).as_deref(), Some("succeeded"));
    assert_eq!(value(&todo).as_deref(), Some("incomplete"));
    assert_eq!(value(&tokens).as_deref(), Some("incomplete"));
    assert_eq!(value(&asked).as_deref(), Some("awaiting_input"));
    assert_eq!(value(&answered).as_deref(), Some("succeeded"));
    assert_eq!(value(&elsewhere).as_deref(), Some("awaiting_input"));
}

/// A turn that ends records whether it left work, once: the poll reads
/// that, not its events.
#[test]
fn a_turn_that_ends_records_whether_it_left_work() {
    let tmp = tempfile::tempdir().unwrap();
    let store = open(tmp.path());
    let (_, c) = project(&store, "p");
    turn(
        &store,
        &c,
        "open",
        Some(RunStatus::Succeeded),
        &[plan(&["pending"])],
        "ok",
    );
    turn(
        &store,
        &c,
        "closed",
        Some(RunStatus::Succeeded),
        &[plan(&["completed"])],
        "ok",
    );
    turn(&store, &c, "still", None, &[plan(&["pending"])], "");
    assert_eq!(run_incomplete(&store, "aopen"), Some(true));
    assert_eq!(run_incomplete(&store, "aclosed"), Some(false));
    assert_eq!(run_incomplete(&store, "astill"), None, "not ended yet");
    // A turn the daemon's restart ended is recorded as it ends too.
    store.fail_interrupted_messages().unwrap();
    assert_eq!(run_incomplete(&store, "astill"), Some(true));
}

/// A fork's copies keep what their turn left.
#[test]
fn a_forks_copies_keep_what_their_turn_left() {
    let tmp = tempfile::tempdir().unwrap();
    let store = open(tmp.path());
    let (p, c) = project(&store, "p");
    turn(
        &store,
        &c,
        "open",
        Some(RunStatus::Succeeded),
        &[plan(&["pending"])],
        "ok",
    );
    let fork = store
        .create_conversation(
            &p,
            od_contracts::CreateConversationRequest {
                seed_from_conversation_id: Some(c.clone()),
                ..od_contracts::CreateConversationRequest::default()
            },
        )
        .unwrap()
        .id;
    let copied: Option<bool> = store
        .with_conn(|conn| {
            Ok(conn.query_row(
                "SELECT run_incomplete FROM messages WHERE conversation_id = ?1 AND role = 'assistant'",
                [&fork],
                |r| r.get(0),
            )?)
        })
        .unwrap();
    assert_eq!(copied, Some(true));
}

/// A database from before `run_incomplete`: its turns read as before, from
/// their events.
#[test]
fn a_database_from_before_run_incomplete_reads_its_events_once() {
    let tmp = tempfile::tempdir().unwrap();
    let store = open(tmp.path());
    let (todo, c) = project(&store, "open todo");
    turn(
        &store,
        &c,
        "todo",
        Some(RunStatus::Succeeded),
        &[plan(&["pending"])],
        "ok",
    );
    let (tokens, c) = project(&store, "max tokens");
    turn(
        &store,
        &c,
        "tokens",
        Some(RunStatus::Succeeded),
        &[json!({"type": "usage", "stopReason": "length"})],
        "ok",
    );
    let (done, c) = project(&store, "done");
    turn(
        &store,
        &c,
        "done",
        Some(RunStatus::Succeeded),
        &[plan(&["completed"])],
        "ok",
    );
    let (failed, c) = project(&store, "failed");
    turn(
        &store,
        &c,
        "failed",
        Some(RunStatus::Failed),
        &[plan(&["pending"])],
        "x",
    );
    drop(store);
    let conn = Connection::open(tmp.path().join("app.sqlite")).unwrap();
    conn.execute_batch(&format!(
        "DROP INDEX idx_messages_runs; DROP INDEX idx_messages_newest; \
         ALTER TABLE messages DROP COLUMN run_incomplete; ALTER TABLE messages DROP COLUMN keep_json; \
         PRAGMA user_version = {};",
        db::schema_version() - 2
    ))
    .unwrap();
    drop(conn);

    let store = open(tmp.path());
    for id in ["atodo", "atokens", "adone", "afailed"] {
        assert_eq!(run_incomplete(&store, id), None, "{id} from before");
    }
    let now = by_project(store.stored_run_statuses().unwrap());
    assert_eq!(now, by_project(before(&store)));
    assert!(now[&todo].incomplete);
    assert!(now[&tokens].incomplete);
    assert!(!now[&done].incomplete);
    assert!(!now[&failed].incomplete);
    // The poll writes nothing (a `GET`); a turn ended again now has its
    // column, and that is what counts.
    assert_eq!(run_incomplete(&store, "atodo"), None);
    assert_eq!(by_project(store.stored_run_statuses().unwrap()), now);
    store
        .with_conn(|conn| {
            conn.execute(
                "UPDATE messages SET run_incomplete = 0 WHERE id = 'atodo'",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    assert!(!by_project(store.stored_run_statuses().unwrap())[&todo].incomplete);
}

/// One turn of the model: in conversation `conversation` of project
/// `project`; `status` `None` is still running.
#[derive(Debug, Clone)]
struct Turn {
    project: usize,
    conversation: usize,
    status: Option<RunStatus>,
    events: Vec<Value>,
    /// `events_json` stored by hand, as a turn from an older build may
    /// hold (so written before the column too).
    raw_events: Option<String>,
    asks: bool,
    /// Written before `run_incomplete`: NULL.
    old: bool,
    started_at: i64,
    ended_at: i64,
    /// A message without a run after it (a reply typed, an assistant
    /// message put by the client).
    then: Option<(MessageRole, bool)>,
}

fn status() -> impl Strategy<Value = Option<RunStatus>> {
    prop_oneof![
        Just(None),
        Just(Some(RunStatus::Succeeded)),
        Just(Some(RunStatus::Succeeded)),
        Just(Some(RunStatus::Failed)),
        Just(Some(RunStatus::Canceled)),
    ]
}

fn event() -> impl Strategy<Value = Value> {
    prop_oneof![
        prop::collection::vec(
            prop_oneof![Just("completed"), Just("pending"), Just("in_progress")],
            0..3
        )
        .prop_map(|s| plan(&s)),
        prop_oneof![Just("max_tokens"), Just("length"), Just("end_turn")]
            .prop_map(|r| json!({"type": "usage", "stopReason": r})),
        Just(json!({"type": "text_delta", "delta": "hi"})),
        Just(json!({"type": "tool_use", "name": "Write", "input": {"content": "<p>"}})),
    ]
}

fn turns() -> impl Strategy<Value = Vec<Turn>> {
    let raw = prop_oneof![
        3 => Just(None),
        1 => Just(Some("not json".to_owned())),
        1 => Just(Some(r#"{"type": "usage", "stopReason": "max_tokens"}"#.to_owned())),
        1 => Just(Some(r#"[{"type": "usage", "stopReason": "max_tokens", "stopReason": 1}]"#.to_owned())),
    ];
    let then = prop_oneof![
        3 => Just(None),
        1 => any::<bool>().prop_map(|asks| Some((MessageRole::User, asks))),
        1 => any::<bool>().prop_map(|asks| Some((MessageRole::Assistant, asks))),
    ];
    prop::collection::vec(
        (
            0..4usize,
            0..2usize,
            status(),
            prop::collection::vec(event(), 0..4),
            raw,
            any::<bool>(),
            any::<bool>(),
            0..4i64,
            0..4i64,
            then,
        )
            .prop_map(
                |(
                    project,
                    conversation,
                    status,
                    events,
                    raw_events,
                    asks,
                    old,
                    started_at,
                    ended_at,
                    then,
                )| Turn {
                    project,
                    conversation,
                    status,
                    events,
                    raw_events,
                    asks,
                    old,
                    started_at,
                    ended_at,
                    then,
                },
            ),
        0..14,
    )
}

const ASK: &str = r#"<ask-question id="q"></ask-question>"#;

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    /// Any history of turns (ties in time, turns from before the column,
    /// events that do not parse, the newest message in another
    /// conversation) reads as the query before read it, and again the
    /// same once the old turns are filled in.
    #[test]
    fn any_history_reads_as_before(turns in turns()) {
        let tmp = tempfile::tempdir().unwrap();
        let store = open(tmp.path());
        let projects: Vec<(String, [String; 2])> = (0..4)
            .map(|i| {
                let (p, c) = project(&store, &format!("p{i}"));
                let c2 = conversation(&store, &p);
                (p, [c, c2])
            })
            .collect();
        // Distinct creation times: the old window broke ties between
        // conversations by chance.
        let mut clock = 100i64;
        for (i, t) in turns.iter().enumerate() {
            let c = &projects[t.project].1[t.conversation];
            let id = i.to_string();
            turn(&store, c, &id, t.status, &t.events, if t.asks { ASK } else { "ok" });
            let assistant = format!("a{id}");
            store.with_conn(|conn| {
                conn.execute(
                    "UPDATE messages SET created_at = ?2 WHERE id = ?1",
                    params![format!("u{id}"), clock],
                )?;
                conn.execute(
                    "UPDATE messages SET created_at = ?2, started_at = ?3, \
                     ended_at = CASE WHEN ended_at IS NULL THEN NULL ELSE ?4 END \
                     WHERE id = ?1",
                    params![assistant, clock + 1, t.started_at, t.ended_at],
                )?;
                if let Some(raw) = &t.raw_events {
                    conn.execute(
                        "UPDATE messages SET events_json = ?2 WHERE id = ?1",
                        params![assistant, raw],
                    )?;
                }
                if t.old || t.raw_events.is_some() {
                    conn.execute(
                        "UPDATE messages SET run_incomplete = NULL WHERE id = ?1",
                        [&assistant],
                    )?;
                }
                Ok(())
            }).unwrap();
            clock += 2;
            if let Some((role, asks)) = t.then {
                let m = format!("m{id}");
                store.upsert_message(c, &m, role, if asks { ASK } else { "ok" }, None).unwrap();
                store.with_conn(|conn| {
                    conn.execute(
                        "UPDATE messages SET created_at = ?2 WHERE id = ?1",
                        params![m, clock],
                    )?;
                    Ok(())
                }).unwrap();
                clock += 1;
            }
        }
        let expected = by_project(before(&store));
        prop_assert_eq!(&by_project(store.stored_run_statuses().unwrap()), &expected);
        prop_assert_eq!(&by_project(store.stored_run_statuses().unwrap()), &expected);
    }
}

/// #522's data: 200 projects of 30 runs, each holding ≥ 100 KB of events
/// (`Write` calls carrying a page), written before `run_incomplete`.
/// Opening it migrates; the first poll reads each latest run's events;
/// every later poll stays within 30 ms, and a message saved while polls
/// run back to back waits ≤ 20 ms at p90 (release):
/// `cargo test -p od-store --release --test run_status -- --ignored --nocapture`
#[test]
#[ignore = "seeds ~650 MB; run in release by hand"]
fn status_poll_over_a_heavy_data_folder() {
    use std::time::{Duration, Instant};
    const PROJECTS: usize = 200;
    const RUNS: usize = 30;
    let tmp = tempfile::tempdir().unwrap();
    let store = open(tmp.path());
    let page = "<section class=\"hero\">".to_owned() + &"x".repeat(1_000) + "</section>";
    let events: Vec<Value> = (0..100)
        .map(|i| {
            json!({"type": "tool_use", "name": "Write",
                "input": {"file_path": format!("p{i}.html"), "content": page}})
        })
        .chain([
            plan(&["completed", "pending"]),
            json!({"type": "usage", "stopReason": "end_turn"}),
        ])
        .collect();
    let events = serde_json::to_string(&events).unwrap();
    assert!(events.len() >= 100_000);
    let ids: Vec<(String, String)> = (0..PROJECTS)
        .map(|i| project(&store, &format!("p{i}")))
        .collect();
    store
        .with_conn(|conn| {
            conn.execute_batch("BEGIN")?;
            let mut insert = conn.prepare(
                "INSERT INTO messages (id, conversation_id, role, content, run_id, run_status, \
                 position, events_json, started_at, ended_at, created_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?9)",
            )?;
            let mut t = 0i64;
            for (p, (_, c)) in ids.iter().enumerate() {
                for r in 0..RUNS {
                    t += 10;
                    let pos = i64::try_from(2 * r).unwrap();
                    insert.execute(params![
                        format!("u{p}-{r}"),
                        c,
                        "user",
                        "make it",
                        None::<String>,
                        None::<String>,
                        pos,
                        None::<String>,
                        t,
                        None::<i64>
                    ])?;
                    insert.execute(params![
                        format!("a{p}-{r}"),
                        c,
                        "assistant",
                        "done",
                        format!("r{p}-{r}"),
                        "succeeded",
                        pos + 1,
                        events,
                        t + 1,
                        t + 5
                    ])?;
                }
            }
            drop(insert);
            conn.execute_batch("COMMIT")?;
            Ok(())
        })
        .unwrap();
    drop(store);
    let conn = Connection::open(tmp.path().join("app.sqlite")).unwrap();
    conn.execute_batch(&format!(
        "DROP INDEX idx_messages_runs; DROP INDEX idx_messages_newest; \
         ALTER TABLE messages DROP COLUMN run_incomplete; ALTER TABLE messages DROP COLUMN keep_json; \
         PRAGMA user_version = {};",
        db::schema_version() - 2
    ))
    .unwrap();
    drop(conn);
    let size = std::fs::metadata(tmp.path().join("app.sqlite"))
        .unwrap()
        .len();

    let opened = Instant::now();
    let store = open(tmp.path());
    let migration = opened.elapsed();
    let timed = || {
        let start = Instant::now();
        let list = store.stored_run_statuses().unwrap();
        (start.elapsed(), list)
    };
    let (first, list) = timed();
    assert_eq!(list.len(), PROJECTS);
    assert!(list.iter().all(|s| s.incomplete && !s.awaiting_input));
    let mut polls: Vec<Duration> = (0..7).map(|_| timed().0).collect();
    polls.sort();
    let median = polls[polls.len() / 2];

    // Saves while polls run back to back (`PUT …/messages/{mid}`).
    let polling = std::sync::atomic::AtomicBool::new(true);
    let mut saves: Vec<Duration> = std::thread::scope(|s| {
        s.spawn(|| {
            while polling.load(std::sync::atomic::Ordering::Relaxed) {
                store.stored_run_statuses().unwrap();
            }
        });
        let conversation = &ids[0].1;
        let saves = (0..30)
            .map(|i| {
                std::thread::sleep(Duration::from_millis(7));
                let start = Instant::now();
                store
                    .upsert_message(
                        conversation,
                        &format!("put{i}"),
                        MessageRole::User,
                        "hi",
                        None,
                    )
                    .unwrap();
                start.elapsed()
            })
            .collect();
        polling.store(false, std::sync::atomic::Ordering::Relaxed);
        saves
    });
    saves.sort();
    let p90 = saves[saves.len() * 9 / 10];
    eprintln!(
        "db {} MB; open with migration {migration:?}; first poll {first:?}; \
         polls {polls:?} (median {median:?}); save p50 {:?} p90 {p90:?} max {:?}",
        size / 1_000_000,
        saves[saves.len() / 2],
        saves[saves.len() - 1]
    );
    assert!(
        median <= Duration::from_millis(30),
        "a poll took {median:?}"
    );
    assert!(p90 <= Duration::from_millis(20), "a save waited {p90:?}");
}
