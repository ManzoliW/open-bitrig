//! Runs a thread's turns, one after the other.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use rig_proto::chat::*;
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

use crate::chat::{Inner, Live, Running};
use crate::credentials::Home;
use crate::provider::{End, Turn, TurnIo, Update};
use crate::redact::{Redactor, Stream};
use crate::store::{StartedTurn, StoreError, new_id};
use crate::{Access, Host, TurnInfo};

/// How long an agent gets to stop by itself before it is killed.
pub(crate) const STOP_GRACE: Duration = Duration::from_secs(10);
/// Text is stored and sent in pieces this far apart, not word by word.
const TEXT_EVERY: Duration = Duration::from_millis(120);
const MAX_OUTPUT: usize = 16 * 1024;
const MAX_TITLE: usize = 2 * 1024;
const MAX_DETAIL: usize = 128 * 1024;

/// Takes a message and starts its turn if it need not wait.
pub(crate) fn send(
    inner: &Arc<Inner>,
    thread: &str,
    author: &ChatMember,
    key: &str,
    text: &str,
) -> Result<ChatSendResult, StoreError> {
    let live = inner.live(thread);
    // Held over both, so nobody can stop a turn before it is known here.
    let sent = live.running(|running| {
        let mut sent = inner.store.send(thread, author, key, text)?;
        if let Some(started) = sent.started.take() {
            *running = Some(start(inner, &live, thread, started));
        }
        Ok::<_, StoreError>(sent)
    })?;
    live.announce();
    Ok(ChatSendResult {
        id: sent.id,
        queued: sent.queued,
    })
}

/// Starts the next waiting message if the thread is free for it.
pub(crate) fn advance(inner: &Arc<Inner>, thread: &str) -> Result<(), StoreError> {
    let live = inner.live(thread);
    live.running(|running| {
        if let Some(started) = inner.store.next_turn(thread)? {
            *running = Some(start(inner, &live, thread, started));
        }
        Ok::<_, StoreError>(())
    })?;
    live.announce();
    Ok(())
}

fn start(inner: &Arc<Inner>, live: &Arc<Live>, thread: &str, started: StartedTurn) -> Running {
    let (stop, stopped) = watch::channel(false);
    let (turn, author) = (started.id.clone(), started.author.clone());
    let (inner, live, thread) = (Arc::clone(inner), Arc::clone(live), thread.to_owned());
    tokio::spawn(async move {
        let id = started.id.clone();
        let end = Runner::new(&inner, &live, &thread, &id)
            .run(started, stopped)
            .await
            .unwrap_or_else(|error| {
                tracing::error!(%error, "a chat turn could not be recorded");
                End::Failed(ChatTurnError::Provider)
            });
        finish(&inner, &live, &thread, id, end);
    });
    Running {
        turn,
        author,
        stop,
        stopped_by: None,
        asked: HashMap::new(),
    }
}

fn finish(inner: &Arc<Inner>, live: &Arc<Live>, thread: &str, id: String, end: End) {
    let ended = live.running(|running| {
        let (state, error) = match end {
            End::Completed => (ChatTurnState::Completed, None),
            End::Stopped => (ChatTurnState::Stopped, None),
            End::Failed(error) => (ChatTurnState::Failed, Some(error)),
        };
        let stopped_by = running
            .take()
            .and_then(|running| running.stopped_by)
            .filter(|_| state == ChatTurnState::Stopped);
        inner.store.end_turn(
            thread,
            &ChatTurn {
                id,
                state,
                error,
                stopped_by,
            },
        )
    });
    live.announce();
    if let Err(error) = ended.and_then(|()| advance(inner, thread)) {
        tracing::error!(%error, "a chat turn could not be ended");
    }
}

/// An agent's message that is still being written.
struct Draft {
    id: String,
    stream: Stream,
    /// Cleaned and not stored yet.
    unsent: String,
    /// All of it so far, cleaned.
    shown: String,
}

struct Runner<'a> {
    inner: &'a Arc<Inner>,
    live: &'a Live,
    thread: &'a str,
    turn: &'a str,
    redactor: Redactor,
    drafts: Vec<Draft>,
    /// Approval ids by the provider's own.
    asked: HashMap<String, String>,
}

impl<'a> Runner<'a> {
    fn new(inner: &'a Arc<Inner>, live: &'a Live, thread: &'a str, turn: &'a str) -> Self {
        Self {
            inner,
            live,
            thread,
            turn,
            redactor: Redactor::default(),
            drafts: Vec::new(),
            asked: HashMap::new(),
        }
    }

    /// The thread owner's login, if this message may use it.
    async fn home(&self, thread: &ChatThread, author: &ChatMember) -> Result<Home, ChatTurnError> {
        // Either may have been removed while the message waited.
        let host = &self.inner.host;
        if ![author, &thread.owner]
            .iter()
            .all(|member| host.allows(member, &thread.project, Access::Write))
        {
            return Err(ChatTurnError::AccessRemoved);
        }
        let credentials = &self.inner.credentials;
        if author.id != thread.owner.id {
            // Asked again: it may have changed while the message waited.
            match credentials.login(&thread.owner.id, thread.provider).await {
                ChatLogin::ApiKey => {}
                ChatLogin::Subscription => return Err(ChatTurnError::OwnerOnly),
                ChatLogin::None => return Err(ChatTurnError::NotSignedIn),
            }
        }
        credentials
            .home(&thread.owner.id, thread.provider)
            .map_err(|error| {
                tracing::error!(%error, "a member's credential home is not usable");
                ChatTurnError::NotSignedIn
            })
    }

    async fn run(
        &mut self,
        started: StartedTurn,
        mut stop: watch::Receiver<bool>,
    ) -> Result<End, StoreError> {
        let thread = self.inner.store.thread(self.thread)?;
        let Some(provider) = self.inner.providers.get(&thread.provider) else {
            return Ok(End::Failed(ChatTurnError::NotInstalled));
        };
        let home = match self.home(&thread, &started.author).await {
            Ok(home) => home,
            Err(error) => return Ok(End::Failed(error)),
        };
        if *stop.borrow() {
            return Ok(End::Stopped);
        }
        let info = TurnInfo {
            id: self.turn.to_owned(),
            thread: thread.clone(),
            author: started.author.clone(),
        };
        let _ended = TellEnded(&*self.inner.host, self.turn);
        let tools = self.inner.host.tools(&info);
        let mut secrets = home.secrets.clone();
        secrets.extend(tools.iter().flat_map(|tools| tools.secrets.clone()));
        self.redactor = Redactor::new(secrets);
        let (updates, mut inbox) = mpsc::channel(256);
        // A task of its own, so that a panic in it ends the turn and not the
        // thread.
        let mut task = tokio::spawn(provider.run(
            Turn {
                cwd: PathBuf::from(&thread.worktree),
                prompt: prompt(&started),
                model: thread.model.clone(),
                session: self.inner.store.session(self.thread)?,
                home,
                tools,
            },
            TurnIo {
                updates,
                stop: stop.clone(),
            },
        ));
        let _abort = AbortOnDrop(task.abort_handle());

        let mut end = None;
        let mut deadline: Option<Instant> = None;
        let mut flush = tokio::time::interval(TEXT_EVERY);
        flush.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                update = inbox.recv() => match update {
                    Some(update) => self.update(update)?,
                    // Read to the end, also after the task is done.
                    None => break,
                },
                result = &mut task, if end.is_none() => {
                    end = Some(result.unwrap_or_else(|error| {
                        if !error.is_cancelled() {
                            tracing::error!("a chat provider panicked");
                        }
                        End::Failed(ChatTurnError::Provider)
                    }));
                }
                _ = flush.tick(), if self.drafts.iter().any(|d| !d.unsent.is_empty()) => {
                    self.store_text()?;
                }
                _ = stop.wait_for(|stop| *stop), if deadline.is_none() => {
                    deadline = Some(Instant::now() + STOP_GRACE);
                }
                () = tokio::time::sleep_until(deadline.unwrap_or_else(Instant::now)),
                    if deadline.is_some() && end.is_none() =>
                {
                    task.abort();
                }
            }
        }
        let end = match end {
            Some(end) => end,
            None => task.await.unwrap_or(End::Failed(ChatTurnError::Provider)),
        };
        // What was cut off mid-sentence still belongs to the conversation.
        for mut draft in std::mem::take(&mut self.drafts) {
            draft.shown += &draft.stream.finish(&self.redactor);
            if !draft.shown.is_empty() {
                self.message(&draft.id, draft.shown)?;
            }
        }
        Ok(match end {
            End::Failed(_) if deadline.is_some() => End::Stopped,
            end => end,
        })
    }

    fn update(&mut self, update: Update) -> Result<(), StoreError> {
        let store = &self.inner.store;
        match update {
            Update::Session(session) => store.set_session(self.thread, Some(&session))?,
            Update::Text { id, text } => {
                let at = match self.drafts.iter().position(|d| d.id == id) {
                    Some(at) => at,
                    None => {
                        self.drafts.push(Draft {
                            id,
                            stream: Stream::default(),
                            unsent: String::new(),
                            shown: String::new(),
                        });
                        self.drafts.len() - 1
                    }
                };
                let draft = &mut self.drafts[at];
                let clean = draft.stream.push(&self.redactor, &text);
                draft.unsent += &clean;
                draft.shown += &clean;
            }
            Update::Message { id, text } => {
                self.drafts.retain(|d| d.id != id);
                if !text.is_empty() {
                    self.message(&id, self.redactor.clean(&text))?;
                }
            }
            Update::Tool(tool) => {
                // Text before a step is shown before it.
                self.store_text()?;
                let tool = ChatTool {
                    id: self.own(&tool.id),
                    turn: self.turn.to_owned(),
                    name: self.clean(&tool.name, MAX_TITLE),
                    title: self.clean(&tool.title, MAX_TITLE),
                    status: tool.status,
                    output: tool.output.map(|output| self.clean(&output, MAX_OUTPUT)),
                };
                self.event(&ChatEventBody::Tool { tool })?;
            }
            Update::Ask { id, ask, answer } => {
                self.store_text()?;
                let approval = ChatApproval {
                    id: new_id(),
                    turn: self.turn.to_owned(),
                    title: self.clean(&ask.title, MAX_TITLE),
                    detail: self.clean(&ask.detail, MAX_DETAIL),
                    reason: ask.reason.map(|reason| self.clean(&reason, MAX_TITLE)),
                    state: ChatApprovalState::Pending,
                    only: None,
                    by: None,
                };
                let key = approval.id.clone();
                self.live.running(|running| {
                    if let Some(running) = running {
                        running.asked.insert(key.clone(), answer);
                    }
                });
                self.asked.insert(id, key);
                self.inner.store.ask(self.thread, approval)?;
                self.live.announce();
            }
            Update::Withdrawn { id } => {
                if let Some(id) = self.asked.remove(&id) {
                    let expired = ChatApprovalState::Expired;
                    let (_, was_open) = store.answer(self.thread, &id, expired, None)?;
                    if was_open {
                        self.live.running(|running| {
                            if let Some(running) = running {
                                running.asked.remove(&id);
                            }
                        });
                        self.live.announce();
                    }
                }
            }
        }
        Ok(())
    }

    fn event(&self, body: &ChatEventBody) -> Result<(), StoreError> {
        self.inner.store.append(self.thread, body)?;
        self.live.announce();
        Ok(())
    }

    /// The provider's ids are only unique within a turn.
    fn own(&self, id: &str) -> String {
        format!("{}/{id}", self.turn)
    }

    fn clean(&self, text: &str, max: usize) -> String {
        cut(self.redactor.clean(text), max)
    }

    fn message(&self, id: &str, text: String) -> Result<(), StoreError> {
        self.event(&ChatEventBody::Message {
            message: ChatMessage {
                id: self.own(id),
                turn: self.turn.to_owned(),
                author: None,
                text,
            },
        })
    }

    fn store_text(&mut self) -> Result<(), StoreError> {
        for at in 0..self.drafts.len() {
            let text = std::mem::take(&mut self.drafts[at].unsent);
            if !text.is_empty() {
                self.event(&ChatEventBody::Delta {
                    turn: self.turn.to_owned(),
                    message: self.own(&self.drafts[at].id),
                    text,
                })?;
            }
        }
        Ok(())
    }
}

struct TellEnded<'a>(&'a dyn Host, &'a str);

impl Drop for TellEnded<'_> {
    fn drop(&mut self) {
        self.0.turn_ended(self.1);
    }
}

struct AbortOnDrop(tokio::task::AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// The agent should know who is talking. The name cannot break out of its
/// brackets, and with it in front no message is taken for a slash command.
fn prompt(started: &StartedTurn) -> String {
    let name: String = started
        .author
        .name
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '[' | ']'))
        .collect();
    format!("[{name}] {}", started.text)
}

fn cut(mut text: String, max: usize) -> String {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let hidden = text.len() - end;
    text.truncate(end);
    text.push_str(&format!("\n… {hidden} more bytes are not shown"));
    text
}
