//! What a hub remembers of its threads, in SQLite.
//!
//! Each change writes its rows and its events in one transaction, and the
//! thread's `seq` counts up in it. So the events alone tell the whole story,
//! in order and without holes, and [`Store::events_after`] serves a replay
//! and the live stream alike.
//!
//! The tables start with `chat_` and keep their own migration list, because
//! the hub keeps its members and machines in the same file.

use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use rig_proto::chat::{
    CHAT_MAX_QUEUE, ChatApproval, ChatApprovalState, ChatEvent, ChatEventBody, ChatMember,
    ChatMessage, ChatProvider, ChatQueueItem, ChatThread, ChatTurn, ChatTurnError, ChatTurnState,
};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, TransactionBehavior, params};

/// Applied in order, each once. Only ever add to the end.
const MIGRATIONS: &[&str] = &[
    "
CREATE TABLE chat_threads (
    id TEXT PRIMARY KEY,
    project TEXT NOT NULL,
    title TEXT NOT NULL,
    owner_id TEXT NOT NULL,
    owner_name TEXT NOT NULL,
    provider TEXT NOT NULL,
    model TEXT,
    worktree TEXT NOT NULL,
    branch TEXT NOT NULL,
    session TEXT,
    created_ms INTEGER NOT NULL,
    updated_ms INTEGER NOT NULL,
    last_seq INTEGER NOT NULL DEFAULT 0,
    queue_seq INTEGER NOT NULL DEFAULT 0,
    paused INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE chat_messages (
    position INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    thread TEXT NOT NULL REFERENCES chat_threads(id) ON DELETE CASCADE,
    turn TEXT,
    author_id TEXT,
    author_name TEXT,
    send_key TEXT,
    text TEXT NOT NULL,
    queued INTEGER NOT NULL,
    created_ms INTEGER NOT NULL,
    UNIQUE (thread, author_id, send_key)
);
CREATE INDEX chat_queue ON chat_messages(thread, position) WHERE queued = 1;
CREATE TABLE chat_turns (
    id TEXT PRIMARY KEY,
    thread TEXT NOT NULL REFERENCES chat_threads(id) ON DELETE CASCADE,
    state TEXT NOT NULL,
    first_seq INTEGER NOT NULL,
    started_ms INTEGER NOT NULL,
    ended_ms INTEGER
);
CREATE UNIQUE INDEX chat_one_turn ON chat_turns(thread) WHERE state = 'running';
CREATE TABLE chat_approvals (
    id TEXT PRIMARY KEY,
    thread TEXT NOT NULL REFERENCES chat_threads(id) ON DELETE CASCADE,
    turn TEXT NOT NULL,
    title TEXT NOT NULL,
    detail TEXT NOT NULL,
    reason TEXT,
    state TEXT NOT NULL,
    by_id TEXT,
    by_name TEXT,
    asked_ms INTEGER NOT NULL,
    answered_ms INTEGER
);
CREATE INDEX chat_pending ON chat_approvals(thread) WHERE state = 'pending';
CREATE TABLE chat_events (
    thread TEXT NOT NULL REFERENCES chat_threads(id) ON DELETE CASCADE,
    seq INTEGER NOT NULL,
    at_ms INTEGER NOT NULL,
    body TEXT NOT NULL,
    PRIMARY KEY (thread, seq)
) WITHOUT ROWID;
",
    "
ALTER TABLE chat_approvals ADD COLUMN only_id TEXT;
ALTER TABLE chat_approvals ADD COLUMN only_name TEXT;
",
];

/// The most one [`Store::events_after`] returns.
const BATCH_EVENTS: usize = 256;
const BATCH_BYTES: usize = 512 * 1024;
const TITLE_CHARS: usize = 60;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("the chat database failed: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("the chat database holds something this version cannot read: {0}")]
    Json(#[from] serde_json::Error),
    #[error("the chat database was written by a newer version of rig")]
    Newer,
    #[error("no such thread")]
    NoThread,
    #[error("that message is no longer waiting")]
    NotQueued,
    #[error("only the author can change a waiting message")]
    NotAuthor,
    #[error("the queue is full")]
    QueueFull,
    #[error("no such approval request")]
    NoApproval,
    #[error("only {0} may allow this: it uses their access")]
    NotYours(String),
}

type Result<T> = std::result::Result<T, StoreError>;

pub struct NewThread {
    pub id: String,
    pub project: String,
    /// Empty to take it from the first message.
    pub title: String,
    pub owner: ChatMember,
    pub provider: ChatProvider,
    pub model: Option<String>,
    pub worktree: String,
    pub branch: String,
}

/// A turn that was just marked as running.
#[derive(Debug, Clone)]
pub struct StartedTurn {
    pub id: String,
    pub author: ChatMember,
    pub text: String,
}

#[derive(Debug)]
pub struct Sent {
    pub id: String,
    pub queued: bool,
    /// Set when the message did not have to wait.
    pub started: Option<StartedTurn>,
}

pub struct Store {
    conn: Mutex<Connection>,
}

pub(crate) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// 128 random bits in hex.
pub(crate) fn new_id() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("the OS always has random bytes");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

impl Store {
    /// Opens or makes the database. It may be the hub's own file.
    pub fn open(path: &Path) -> Result<Self> {
        Self::from_connection(Connection::open(path)?)
    }

    /// Takes a connection of its own; another one to the same file is fine.
    pub fn from_connection(mut conn: Connection) -> Result<Self> {
        conn.busy_timeout(Duration::from_secs(5))?;
        // Answers with the mode it got: `memory` for a database in memory.
        conn.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))?;
        conn.execute_batch("PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON;")?;
        migrate(&mut conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn conn(&self) -> MutexGuard<'_, Connection> {
        // A transaction rolls back when a panic drops it, so the connection
        // behind a poisoned lock is still good.
        self.conn.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Runs `f` in a transaction that is committed when it succeeds.
    fn write<T>(&self, f: impl FnOnce(&Transaction<'_>) -> Result<T>) -> Result<T> {
        let mut conn = self.conn();
        // Immediate: the hub writes to the same file, and a transaction that
        // turns from reading to writing cannot wait for it.
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let value = f(&tx)?;
        tx.commit()?;
        Ok(value)
    }

    /// After a restart: ends the turns that were running as `interrupted`,
    /// expires their approval requests and pauses their queues. Returns how
    /// many turns there were.
    pub fn recover(&self) -> Result<usize> {
        self.write(|tx| {
            let running: Vec<(String, String, u64)> = tx
                .prepare("SELECT thread, id, first_seq FROM chat_turns WHERE state = 'running'")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<rusqlite::Result<_>>()?;
            for (thread, turn, first_seq) in &running {
                for message in unfinished_messages(tx, thread, turn, *first_seq)? {
                    append(tx, thread, &ChatEventBody::Message { message })?;
                }
                let turn = ChatTurn {
                    id: turn.clone(),
                    state: ChatTurnState::Interrupted,
                    error: None,
                    stopped_by: None,
                };
                end_turn(tx, thread, &turn)?;
            }
            Ok(running.len())
        })
    }

    pub fn create_thread(&self, new: &NewThread) -> Result<ChatThread> {
        self.write(|tx| {
            let now = now_ms();
            tx.execute(
                "INSERT INTO chat_threads (id, project, title, owner_id, owner_name, provider,
                 model, worktree, branch, created_ms, updated_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
                params![
                    new.id,
                    new.project,
                    new.title,
                    new.owner.id,
                    new.owner.name,
                    word(&new.provider)?,
                    new.model,
                    new.worktree,
                    new.branch,
                    now
                ],
            )?;
            thread(tx, &new.id)
        })
    }

    /// Every thread, the last active first.
    pub fn threads(&self) -> Result<Vec<ChatThread>> {
        let conn = self.conn();
        let mut statement =
            conn.prepare(&format!("{SELECT_THREAD} ORDER BY t.updated_ms DESC, t.id"))?;
        let rows = statement.query_map([], |r| Ok(read_thread(r)))?;
        rows.map(|row| row?).collect()
    }

    pub fn thread(&self, id: &str) -> Result<ChatThread> {
        thread(&self.conn(), id)
    }

    /// The provider's own id for the conversation, to continue it.
    pub fn session(&self, thread: &str) -> Result<Option<String>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT session FROM chat_threads WHERE id = ?1",
                [thread],
                |r| r.get(0),
            )
            .optional()?
            .flatten())
    }

    pub fn set_session(&self, thread: &str, session: Option<&str>) -> Result<()> {
        self.conn().execute(
            "UPDATE chat_threads SET session = ?2 WHERE id = ?1",
            params![thread, session],
        )?;
        Ok(())
    }

    /// The next events after `seq`, oldest first; empty at the end.
    pub fn events_after(&self, thread: &str, seq: u64) -> Result<Vec<ChatEvent>> {
        let conn = self.conn();
        let mut statement = conn.prepare_cached(
            "SELECT seq, at_ms, body FROM chat_events WHERE thread = ?1 AND seq > ?2
             ORDER BY seq LIMIT ?3",
        )?;
        let mut rows = statement.query(params![thread, seq, BATCH_EVENTS])?;
        let mut events = Vec::new();
        let mut bytes = 0;
        while let Some(row) = rows.next()? {
            let body: String = row.get(2)?;
            bytes += body.len();
            events.push(ChatEvent {
                seq: row.get(0)?,
                at_ms: row.get(1)?,
                body: serde_json::from_str(&body)?,
            });
            if bytes >= BATCH_BYTES {
                break;
            }
        }
        Ok(events)
    }

    pub fn append(&self, thread: &str, body: &ChatEventBody) -> Result<u64> {
        self.write(|tx| append(tx, thread, body))
    }

    /// Takes a member's message: starts a turn with it when the thread is
    /// idle and nothing waits, else queues it. A `key` this author used here
    /// before gives the earlier message again.
    pub fn send(&self, thread: &str, author: &ChatMember, key: &str, text: &str) -> Result<Sent> {
        self.write(|tx| {
            let earlier = tx
                .query_row(
                    "SELECT id, queued FROM chat_messages
                     WHERE thread = ?1 AND author_id = ?2 AND send_key = ?3",
                    params![thread, author.id, key],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((id, queued)) = earlier {
                return Ok(Sent {
                    id,
                    queued,
                    started: None,
                });
            }
            let title: String = tx
                .query_row(
                    "SELECT title FROM chat_threads WHERE id = ?1",
                    [thread],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or(StoreError::NoThread)?;
            let waiting = queue(tx, thread)?.len();
            if waiting >= CHAT_MAX_QUEUE {
                return Err(StoreError::QueueFull);
            }
            let id = new_id();
            tx.execute(
                "INSERT INTO chat_messages
                 (id, thread, author_id, author_name, send_key, text, queued, created_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7)",
                params![id, thread, author.id, author.name, key, text, now_ms()],
            )?;
            if title.is_empty() {
                let title = title_from(text);
                tx.execute(
                    "UPDATE chat_threads SET title = ?2 WHERE id = ?1",
                    params![thread, title],
                )?;
                append(tx, thread, &ChatEventBody::Title { title })?;
            }
            let started = if waiting == 0 {
                start_next(tx, thread)?
            } else {
                None
            };
            if started.is_none() {
                queue_changed(tx, thread)?;
            }
            Ok(Sent {
                id,
                queued: started.is_none(),
                started,
            })
        })
    }

    /// Starts the turn of the first waiting message, unless one is running,
    /// the queue is paused or nothing waits.
    pub fn next_turn(&self, thread: &str) -> Result<Option<StartedTurn>> {
        self.write(|tx| {
            let paused: bool = tx
                .query_row(
                    "SELECT paused FROM chat_threads WHERE id = ?1",
                    [thread],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or(StoreError::NoThread)?;
            if paused {
                return Ok(None);
            }
            let started = start_next(tx, thread)?;
            if started.is_some() {
                queue_changed(tx, thread)?;
            }
            Ok(started)
        })
    }

    pub fn edit_queued(&self, thread: &str, id: &str, author: &str, text: &str) -> Result<()> {
        self.write(|tx| {
            check_author(tx, thread, id, author)?;
            tx.execute(
                "UPDATE chat_messages SET text = ?2 WHERE id = ?1",
                [id, text],
            )?;
            queue_changed(tx, thread)
        })
    }

    pub fn cancel_queued(&self, thread: &str, id: &str, author: &str) -> Result<()> {
        self.write(|tx| {
            check_author(tx, thread, id, author)?;
            tx.execute("DELETE FROM chat_messages WHERE id = ?1", [id])?;
            queue_changed(tx, thread)
        })
    }

    /// Lets the queue run on; [`Store::next_turn`] then starts it.
    pub fn resume_queue(&self, thread: &str) -> Result<()> {
        self.write(|tx| {
            let changed = tx.execute(
                "UPDATE chat_threads SET paused = 0 WHERE id = ?1 AND paused = 1",
                [thread],
            )?;
            if changed > 0 {
                queue_changed(tx, thread)?;
            }
            Ok(())
        })
    }

    /// Ends a running turn and expires what it still asked. Does nothing if
    /// it has ended already.
    pub fn end_turn(&self, thread: &str, turn: &ChatTurn) -> Result<()> {
        self.write(|tx| end_turn(tx, thread, turn))
    }

    /// Records an agent's complete message.
    pub fn agent_message(&self, thread: &str, message: ChatMessage) -> Result<()> {
        self.write(|tx| {
            append(tx, thread, &ChatEventBody::Message { message })?;
            Ok(())
        })
    }

    pub fn ask(&self, thread: &str, approval: ChatApproval) -> Result<()> {
        self.write(|tx| {
            tx.execute(
                "INSERT INTO chat_approvals
                     (id, thread, turn, title, detail, reason, state, asked_ms, only_id, only_name)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'pending', ?7, ?8, ?9)",
                params![
                    approval.id,
                    thread,
                    approval.turn,
                    approval.title,
                    approval.detail,
                    approval.reason,
                    now_ms(),
                    approval.only.as_ref().map(|m| &m.id),
                    approval.only.as_ref().map(|m| &m.name),
                ],
            )?;
            append(tx, thread, &ChatEventBody::Approval { approval })?;
            Ok(())
        })
    }

    /// Records an answer if nobody has answered yet. Returns the request as
    /// it now stands and whether this answer counted. Only the member it is
    /// for may allow it, when it is for one.
    pub fn answer(
        &self,
        thread: &str,
        id: &str,
        state: ChatApprovalState,
        by: Option<&ChatMember>,
    ) -> Result<(ChatApproval, bool)> {
        self.write(|tx| {
            if state == ChatApprovalState::Allowed {
                let only: Option<(Option<String>, Option<String>)> = tx
                    .query_row(
                        "SELECT only_id, only_name FROM chat_approvals
                         WHERE id = ?1 AND thread = ?2",
                        params![id, thread],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                if let Some((Some(only), name)) = only
                    && by.is_none_or(|by| by.id != only)
                {
                    return Err(StoreError::NotYours(name.unwrap_or(only)));
                }
            }
            let won = tx.execute(
                "UPDATE chat_approvals SET state = ?3, by_id = ?4, by_name = ?5, answered_ms = ?6
                 WHERE id = ?1 AND thread = ?2 AND state = 'pending'",
                params![
                    id,
                    thread,
                    word(&state)?,
                    by.map(|m| &m.id),
                    by.map(|m| &m.name),
                    now_ms()
                ],
            )? > 0;
            let approval = approvals(tx, "id = ?1 AND thread = ?2", params![id, thread])?
                .pop()
                .ok_or(StoreError::NoApproval)?;
            if won {
                let approval = approval.clone();
                append(tx, thread, &ChatEventBody::Approval { approval })?;
            }
            Ok((approval, won))
        })
    }
}

fn migrate(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch("CREATE TABLE IF NOT EXISTS chat_migrations (version INTEGER PRIMARY KEY)")?;
    let done: usize = tx.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM chat_migrations",
        [],
        |r| r.get(0),
    )?;
    if done > MIGRATIONS.len() {
        return Err(StoreError::Newer);
    }
    for (index, sql) in MIGRATIONS.iter().enumerate().skip(done) {
        tx.execute_batch(sql)?;
        tx.execute("INSERT INTO chat_migrations VALUES (?1)", [index + 1])?;
    }
    tx.commit()?;
    Ok(())
}

/// A unit variant as its wire name, such as `running`.
fn word<T: serde::Serialize>(value: &T) -> Result<String> {
    match serde_json::to_value(value)? {
        serde_json::Value::String(word) => Ok(word),
        other => Ok(other.to_string()),
    }
}

fn from_word<T: serde::de::DeserializeOwned>(word: String) -> Result<T> {
    Ok(serde_json::from_value(serde_json::Value::String(word))?)
}

const SELECT_THREAD: &str = "
SELECT t.id, t.project, t.title, t.owner_id, t.owner_name, t.provider, t.model, t.worktree,
       t.branch, t.created_ms, t.updated_ms, t.last_seq,
       EXISTS (SELECT 1 FROM chat_turns r WHERE r.thread = t.id AND r.state = 'running'),
       (SELECT COUNT(*) FROM chat_approvals a WHERE a.thread = t.id AND a.state = 'pending')
FROM chat_threads t";

fn read_thread(r: &Row<'_>) -> Result<ChatThread> {
    Ok(ChatThread {
        id: r.get(0)?,
        project: r.get(1)?,
        title: r.get(2)?,
        owner: ChatMember {
            id: r.get(3)?,
            name: r.get(4)?,
        },
        provider: from_word(r.get(5)?)?,
        model: r.get(6)?,
        worktree: r.get(7)?,
        branch: r.get(8)?,
        created_ms: r.get(9)?,
        updated_ms: r.get(10)?,
        last_seq: r.get(11)?,
        running: r.get(12)?,
        waiting_approvals: r.get(13)?,
    })
}

fn thread(conn: &Connection, id: &str) -> Result<ChatThread> {
    conn.query_row(&format!("{SELECT_THREAD} WHERE t.id = ?1"), [id], |r| {
        Ok(read_thread(r))
    })
    .optional()?
    .ok_or(StoreError::NoThread)?
}

/// Adds an event under the thread's next `seq`.
fn append(tx: &Transaction<'_>, thread: &str, body: &ChatEventBody) -> Result<u64> {
    let now = now_ms();
    let seq: u64 = tx
        .query_row(
            "UPDATE chat_threads SET last_seq = last_seq + 1, updated_ms = ?2 WHERE id = ?1
             RETURNING last_seq",
            params![thread, now],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(StoreError::NoThread)?;
    tx.prepare_cached(
        "INSERT INTO chat_events (thread, seq, at_ms, body) VALUES (?1, ?2, ?3, ?4)",
    )?
    .execute(params![thread, seq, now, serde_json::to_string(body)?])?;
    Ok(seq)
}

fn queue(tx: &Transaction<'_>, thread: &str) -> Result<Vec<ChatQueueItem>> {
    let items = tx
        .prepare_cached(
            "SELECT id, author_id, author_name, text FROM chat_messages
             WHERE thread = ?1 AND queued = 1 ORDER BY position",
        )?
        .query_map([thread], |r| {
            Ok(ChatQueueItem {
                id: r.get(0)?,
                author: ChatMember {
                    id: r.get(1)?,
                    name: r.get(2)?,
                },
                text: r.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(items)
}

/// Tells of the queue as it now is, and empties the event that told of it
/// before: texts that were edited or cancelled are not part of the history.
fn queue_changed(tx: &Transaction<'_>, thread: &str) -> Result<()> {
    let items = queue(tx, thread)?;
    if items.is_empty() {
        // Nothing to hold back: the next message starts at once.
        tx.execute("UPDATE chat_threads SET paused = 0 WHERE id = ?1", [thread])?;
    }
    let (paused, before): (bool, u64) = tx.query_row(
        "SELECT paused, queue_seq FROM chat_threads WHERE id = ?1",
        [thread],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let blank = ChatEventBody::Queue {
        items: Vec::new(),
        paused: false,
    };
    tx.execute(
        "UPDATE chat_events SET body = ?3 WHERE thread = ?1 AND seq = ?2",
        params![thread, before, serde_json::to_string(&blank)?],
    )?;
    let seq = append(tx, thread, &ChatEventBody::Queue { items, paused })?;
    tx.execute(
        "UPDATE chat_threads SET queue_seq = ?2 WHERE id = ?1",
        params![thread, seq],
    )?;
    Ok(())
}

/// Moves the first waiting message out of the queue and into a new turn.
fn start_next(tx: &Transaction<'_>, thread: &str) -> Result<Option<StartedTurn>> {
    let running: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM chat_turns WHERE thread = ?1 AND state = 'running')",
        [thread],
        |r| r.get(0),
    )?;
    if running {
        return Ok(None);
    }
    let Some(item) = queue(tx, thread)?.into_iter().next() else {
        return Ok(None);
    };
    let turn = ChatTurn {
        id: new_id(),
        state: ChatTurnState::Running,
        error: None,
        stopped_by: None,
    };
    let started = StartedTurn {
        id: turn.id.clone(),
        author: item.author.clone(),
        text: item.text.clone(),
    };
    let seq = append(tx, thread, &ChatEventBody::Turn { turn })?;
    tx.execute(
        "INSERT INTO chat_turns (id, thread, state, first_seq, started_ms)
         VALUES (?1, ?2, 'running', ?3, ?4)",
        params![started.id, thread, seq, now_ms()],
    )?;
    tx.execute(
        "UPDATE chat_messages SET queued = 0, turn = ?2 WHERE id = ?1",
        params![item.id, started.id],
    )?;
    let message = ChatMessage {
        id: item.id,
        turn: started.id.clone(),
        author: Some(item.author),
        text: item.text,
    };
    append(tx, thread, &ChatEventBody::Message { message })?;
    Ok(Some(started))
}

fn check_author(tx: &Transaction<'_>, thread: &str, id: &str, author: &str) -> Result<()> {
    let found: Option<String> = tx
        .query_row(
            "SELECT author_id FROM chat_messages WHERE id = ?1 AND thread = ?2 AND queued = 1",
            [id, thread],
            |r| r.get(0),
        )
        .optional()?;
    match found {
        None => Err(StoreError::NotQueued),
        Some(found) if found != author => Err(StoreError::NotAuthor),
        Some(_) => Ok(()),
    }
}

fn end_turn(tx: &Transaction<'_>, thread: &str, turn: &ChatTurn) -> Result<()> {
    let changed = tx.execute(
        "UPDATE chat_turns SET state = ?3, ended_ms = ?4
         WHERE id = ?1 AND thread = ?2 AND state = 'running'",
        params![turn.id, thread, word(&turn.state)?, now_ms()],
    )?;
    if changed == 0 {
        return Ok(());
    }
    for mut approval in approvals(tx, "thread = ?1 AND state = 'pending'", params![thread])? {
        tx.execute(
            "UPDATE chat_approvals SET state = 'expired', answered_ms = ?2 WHERE id = ?1",
            params![approval.id, now_ms()],
        )?;
        approval.state = ChatApprovalState::Expired;
        append(tx, thread, &ChatEventBody::Approval { approval })?;
    }
    if turn.error == Some(ChatTurnError::SessionLost) {
        tx.execute(
            "UPDATE chat_threads SET session = NULL WHERE id = ?1",
            [thread],
        )?;
    }
    append(tx, thread, &ChatEventBody::Turn { turn: turn.clone() })?;
    if turn.state != ChatTurnState::Completed && !queue(tx, thread)?.is_empty() {
        tx.execute("UPDATE chat_threads SET paused = 1 WHERE id = ?1", [thread])?;
        queue_changed(tx, thread)?;
    }
    Ok(())
}

fn approvals(
    tx: &Transaction<'_>,
    filter: &str,
    values: impl rusqlite::Params,
) -> Result<Vec<ChatApproval>> {
    let mut statement = tx.prepare(&format!(
        "SELECT id, turn, title, detail, reason, state, by_id, by_name, only_id, only_name
         FROM chat_approvals
         WHERE {filter} ORDER BY asked_ms, id"
    ))?;
    let mut rows = statement.query(values)?;
    let mut found = Vec::new();
    while let Some(r) = rows.next()? {
        let member = |id: usize| -> rusqlite::Result<Option<ChatMember>> {
            let (id, name): (Option<String>, Option<String>) = (r.get(id)?, r.get(id + 1)?);
            Ok(id.zip(name).map(|(id, name)| ChatMember { id, name }))
        };
        found.push(ChatApproval {
            id: r.get(0)?,
            turn: r.get(1)?,
            title: r.get(2)?,
            detail: r.get(3)?,
            reason: r.get(4)?,
            state: from_word(r.get(5)?)?,
            by: member(6)?,
            only: member(8)?,
        });
    }
    Ok(found)
}

/// What a turn's deltas built up without a complete message to follow.
fn unfinished_messages(
    tx: &Transaction<'_>,
    thread: &str,
    turn: &str,
    first_seq: u64,
) -> Result<Vec<ChatMessage>> {
    let mut statement =
        tx.prepare("SELECT body FROM chat_events WHERE thread = ?1 AND seq > ?2 ORDER BY seq")?;
    let mut rows = statement.query(params![thread, first_seq])?;
    let mut open: Vec<ChatMessage> = Vec::new();
    while let Some(row) = rows.next()? {
        match serde_json::from_str(&row.get::<_, String>(0)?)? {
            ChatEventBody::Delta { message, text, .. } => {
                match open.iter_mut().find(|m| m.id == message) {
                    Some(found) => found.text.push_str(&text),
                    None => open.push(ChatMessage {
                        id: message,
                        turn: turn.to_owned(),
                        author: None,
                        text,
                    }),
                }
            }
            ChatEventBody::Message { message } => open.retain(|m| m.id != message.id),
            _ => {}
        }
    }
    Ok(open)
}

fn title_from(text: &str) -> String {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty());
    let line = line.unwrap_or("New chat");
    if line.chars().count() <= TITLE_CHARS {
        return line.to_owned();
    }
    let cut: String = line.chars().take(TITLE_CHARS - 1).collect();
    format!("{}…", cut.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(name: &str) -> ChatMember {
        ChatMember {
            id: format!("id-{name}"),
            name: name.to_owned(),
        }
    }

    fn store_with_thread() -> Store {
        let store = Store::from_connection(Connection::open_in_memory().unwrap()).unwrap();
        add_thread(&store);
        store
    }

    fn add_thread(store: &Store) {
        store
            .create_thread(&NewThread {
                id: "t".into(),
                project: "/p".into(),
                title: String::new(),
                owner: member("Ann"),
                provider: ChatProvider::Codex,
                model: None,
                worktree: "/w".into(),
                branch: "b".into(),
            })
            .unwrap();
    }

    fn ended(id: &str, state: ChatTurnState) -> ChatTurn {
        ChatTurn {
            id: id.to_owned(),
            state,
            error: None,
            stopped_by: None,
        }
    }

    fn last_queue(store: &Store) -> (Vec<String>, bool) {
        store
            .events_after("t", 0)
            .unwrap()
            .into_iter()
            .rev()
            .find_map(|e| match e.body {
                ChatEventBody::Queue { items, paused } => {
                    Some((items.into_iter().map(|i| i.text).collect(), paused))
                }
                _ => None,
            })
            .unwrap_or_default()
    }

    #[test]
    fn migrations_run_once_and_share_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hub.db");
        let hub = Connection::open(&path).unwrap();
        hub.execute_batch("PRAGMA user_version = 7; CREATE TABLE members (id TEXT)")
            .unwrap();
        add_thread(&Store::open(&path).unwrap());
        let again = Store::open(&path).unwrap();
        assert_eq!(again.threads().unwrap().len(), 1);
        let version: u32 = hub
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, 7, "the hub's own migration count is left alone");
        hub.execute("INSERT INTO chat_migrations VALUES (99)", [])
            .unwrap();
        assert!(matches!(Store::open(&path), Err(StoreError::Newer)));
    }

    #[test]
    fn one_turn_at_a_time_and_the_rest_wait_in_order() {
        let store = store_with_thread();
        let first = store.send("t", &member("Ann"), "1", "one").unwrap();
        assert!(!first.queued);
        assert!(store.send("t", &member("Bea"), "1", "two").unwrap().queued);
        assert!(
            store
                .send("t", &member("Ann"), "2", "three")
                .unwrap()
                .queued
        );
        assert!(store.next_turn("t").unwrap().is_none(), "one is running");
        assert_eq!(last_queue(&store).0, ["two", "three"]);

        let turn = first.started.unwrap();
        store
            .end_turn("t", &ended(&turn.id, ChatTurnState::Completed))
            .unwrap();
        let next = store.next_turn("t").unwrap().unwrap();
        assert_eq!((next.text.as_str(), next.author), ("two", member("Bea")));
        assert_eq!(last_queue(&store), (vec!["three".to_owned()], false));
    }

    #[test]
    fn sending_a_key_again_gives_the_same_message() {
        let store = store_with_thread();
        let first = store.send("t", &member("Ann"), "k", "one").unwrap();
        let again = store.send("t", &member("Ann"), "k", "one").unwrap();
        assert_eq!(first.id, again.id);
        assert!(again.started.is_none());
        // Someone else's key is another message.
        assert_ne!(
            store.send("t", &member("Bea"), "k", "x").unwrap().id,
            first.id
        );
    }

    #[test]
    fn only_the_author_changes_a_waiting_message_and_its_old_text_is_gone() {
        let store = store_with_thread();
        store.send("t", &member("Ann"), "1", "one").unwrap();
        let id = store
            .send("t", &member("Bea"), "1", "secret plan")
            .unwrap()
            .id;
        assert!(matches!(
            store.edit_queued("t", &id, "id-Ann", "x"),
            Err(StoreError::NotAuthor)
        ));
        assert!(matches!(
            store.cancel_queued("t", &id, "id-Ann"),
            Err(StoreError::NotAuthor)
        ));
        store
            .edit_queued("t", &id, "id-Bea", "better plan")
            .unwrap();
        assert_eq!(last_queue(&store).0, ["better plan"]);
        store.cancel_queued("t", &id, "id-Bea").unwrap();
        assert!(last_queue(&store).0.is_empty());
        let history = serde_json::to_string(&store.events_after("t", 0).unwrap()).unwrap();
        assert!(!history.contains("plan"));
        assert!(matches!(
            store.cancel_queued("t", &id, "id-Bea"),
            Err(StoreError::NotQueued)
        ));
    }

    #[test]
    fn a_queue_waits_after_anything_but_a_completed_turn() {
        for state in [
            ChatTurnState::Stopped,
            ChatTurnState::Failed,
            ChatTurnState::Interrupted,
        ] {
            let store = store_with_thread();
            let turn = store.send("t", &member("Ann"), "1", "one").unwrap();
            store.send("t", &member("Bea"), "1", "two").unwrap();
            store
                .end_turn("t", &ended(&turn.started.unwrap().id, state))
                .unwrap();
            assert_eq!(last_queue(&store), (vec!["two".to_owned()], true));
            assert!(store.next_turn("t").unwrap().is_none());
            // Another message does not set the queue going either.
            assert!(
                store
                    .send("t", &member("Ann"), "2", "three")
                    .unwrap()
                    .queued
            );
            store.resume_queue("t").unwrap();
            assert_eq!(store.next_turn("t").unwrap().unwrap().text, "two");
        }
    }

    #[test]
    fn the_first_answer_wins_and_is_recorded() {
        let store = store_with_thread();
        store
            .ask(
                "t",
                ChatApproval {
                    id: "a".into(),
                    turn: "x".into(),
                    title: "Bash".into(),
                    detail: "ls".into(),
                    reason: None,
                    state: ChatApprovalState::Pending,
                    only: None,
                    by: None,
                },
            )
            .unwrap();
        assert_eq!(store.thread("t").unwrap().waiting_approvals, 1);
        let (_, won) = store
            .answer("t", "a", ChatApprovalState::Allowed, Some(&member("Bea")))
            .unwrap();
        assert!(won);
        let (approval, won) = store
            .answer("t", "a", ChatApprovalState::Denied, Some(&member("Ann")))
            .unwrap();
        assert!(!won);
        assert_eq!(approval.state, ChatApprovalState::Allowed);
        assert_eq!(approval.by, Some(member("Bea")));
        assert!(matches!(
            store.answer("other", "a", ChatApprovalState::Denied, None),
            Err(StoreError::NoApproval)
        ));
    }

    #[test]
    fn a_restart_interrupts_the_running_turn_and_keeps_its_text() {
        let store = store_with_thread();
        let turn = store.send("t", &member("Ann"), "1", "one").unwrap();
        let turn = turn.started.unwrap().id;
        store.send("t", &member("Bea"), "1", "two").unwrap();
        for text in ["half a ", "sentence"] {
            store
                .append(
                    "t",
                    &ChatEventBody::Delta {
                        turn: turn.clone(),
                        message: "m".into(),
                        text: text.into(),
                    },
                )
                .unwrap();
        }
        let before = store.thread("t").unwrap().last_seq;
        assert_eq!(store.recover().unwrap(), 1);
        assert_eq!(store.recover().unwrap(), 0);
        assert!(!store.thread("t").unwrap().running);
        let after = store.events_after("t", before).unwrap();
        assert!(matches!(&after[0].body, ChatEventBody::Message { message }
            if message.text == "half a sentence" && message.author.is_none()));
        assert!(matches!(&after[1].body, ChatEventBody::Turn { turn }
            if turn.state == ChatTurnState::Interrupted));
        assert_eq!(last_queue(&store), (vec!["two".to_owned()], true));
        assert!(store.next_turn("t").unwrap().is_none());
    }

    #[test]
    fn seqs_have_no_holes_and_batches_continue() {
        let store = store_with_thread();
        for n in 0..(BATCH_EVENTS * 2 + 5) {
            store
                .append(
                    "t",
                    &ChatEventBody::Title {
                        title: n.to_string(),
                    },
                )
                .unwrap();
        }
        let mut seen = Vec::new();
        loop {
            let batch = store
                .events_after("t", seen.last().copied().unwrap_or(0))
                .unwrap();
            if batch.is_empty() {
                break;
            }
            seen.extend(batch.iter().map(|e| e.seq));
        }
        assert_eq!(seen, (1..=seen.len() as u64).collect::<Vec<_>>());
        assert_eq!(seen.len(), BATCH_EVENTS * 2 + 5);
    }

    #[test]
    fn titles_come_from_the_first_line() {
        assert_eq!(title_from("\n  Fix the login \nplease"), "Fix the login");
        assert_eq!(title_from("  "), "New chat");
        let long = title_from(&"é".repeat(100));
        assert_eq!(long.chars().count(), TITLE_CHARS);
    }
}
