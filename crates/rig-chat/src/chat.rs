//! The calls of a client, and the stream of events back to it.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use rig_proto::chat::*;
use rig_proto::methods::{Method, NotificationMethod};
use rig_proto::rpc::{Notification, RpcError};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;

use crate::credentials::Credentials;
use crate::provider::{Ask, Provider};
use crate::store::{NewThread, Store, StoreError, new_id};
use crate::{Access, Host, turn};

/// Threads one connection may have open.
const MAX_OPEN: usize = 64;
const MAX_NAME: usize = 200;

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// All threads of one hub. Cloning gives another handle to the same ones.
#[derive(Clone)]
pub struct Chat {
    pub(crate) inner: Arc<Inner>,
}

pub(crate) struct Inner {
    pub store: Store,
    pub host: Arc<dyn Host>,
    pub credentials: Arc<dyn Credentials>,
    pub providers: HashMap<ChatProvider, Arc<dyn Provider>>,
    live: Mutex<HashMap<String, Arc<Live>>>,
    next_connection: AtomicU64,
}

/// What is not stored of a thread.
pub(crate) struct Live {
    /// Counts up when there is something new to read in the store.
    news: watch::Sender<u64>,
    people: watch::Sender<Vec<ChatPresence>>,
    state: Mutex<LiveState>,
}

#[derive(Default)]
struct LiveState {
    here: HashMap<u64, Here>,
    running: Option<Running>,
}

struct Here {
    member: ChatMember,
    typing_until: Option<Instant>,
}

/// The turn that runs now.
pub(crate) struct Running {
    pub turn: String,
    pub author: ChatMember,
    pub stop: watch::Sender<bool>,
    pub stopped_by: Option<ChatMember>,
    /// The agent's open questions, by approval id.
    pub asked: HashMap<String, oneshot::Sender<bool>>,
}

impl Live {
    fn new() -> Self {
        Self {
            news: watch::Sender::new(0),
            people: watch::Sender::default(),
            state: Mutex::default(),
        }
    }

    /// Tells every open stream to look in the store.
    pub fn announce(&self) {
        self.news.send_modify(|n| *n += 1);
    }

    pub fn running<T>(&self, f: impl FnOnce(&mut Option<Running>) -> T) -> T {
        f(&mut lock(&self.state).running)
    }

    /// Changes who is here, and tells when that makes a difference.
    fn presence(&self, change: impl FnOnce(&mut HashMap<u64, Here>)) {
        let mut state = lock(&self.state);
        change(&mut state.here);
        let now = Instant::now();
        let mut people: Vec<ChatPresence> = Vec::new();
        let mut here: Vec<_> = state.here.iter().collect();
        here.sort_by_key(|(id, _)| **id);
        for (_, one) in here {
            let typing = one.typing_until.is_some_and(|until| until > now);
            match people.iter_mut().find(|p| p.member.id == one.member.id) {
                Some(known) => known.typing |= typing,
                None => people.push(ChatPresence {
                    member: one.member.clone(),
                    typing,
                }),
            }
        }
        self.people.send_if_modified(|old| {
            let changed = *old != people;
            *old = people;
            changed
        });
    }
}

impl Inner {
    pub fn live(&self, thread: &str) -> Arc<Live> {
        let mut all = lock(&self.live);
        if let Some(live) = all.get(thread) {
            return Arc::clone(live);
        }
        let live = Arc::new(Live::new());
        all.insert(thread.to_owned(), Arc::clone(&live));
        live
    }
}

impl From<StoreError> for RpcError {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::NoThread | StoreError::NoApproval => RpcError::not_found(error.to_string()),
            StoreError::NotYours(_) => RpcError::forbidden(error.to_string()),
            StoreError::NotQueued | StoreError::NotAuthor | StoreError::QueueFull => {
                RpcError::failed(error.to_string())
            }
            StoreError::Sqlite(_) | StoreError::Json(_) | StoreError::Newer => {
                tracing::error!(%error, "chat store");
                RpcError::internal("the chat database failed; see the log")
            }
        }
    }
}

fn check_text(text: &str) -> Result<&str, RpcError> {
    let text = text.trim();
    if text.is_empty() {
        return Err(RpcError::invalid_params("the message is empty"));
    }
    if text.len() > CHAT_MAX_TEXT {
        return Err(RpcError::invalid_params("the message is too long"));
    }
    Ok(text)
}

impl Chat {
    /// Takes over the threads in `store`. Turns that were running when the
    /// last process ended are marked `interrupted`, so only one `Chat` may
    /// use a database at a time. Call it inside a Tokio runtime.
    pub fn new(
        store: Store,
        host: Arc<dyn Host>,
        credentials: Arc<dyn Credentials>,
        providers: impl IntoIterator<Item = (ChatProvider, Arc<dyn Provider>)>,
    ) -> Result<Self, StoreError> {
        let interrupted = store.recover()?;
        if interrupted > 0 {
            tracing::warn!(interrupted, "chat turns were running when rigd stopped");
        }
        Ok(Self {
            inner: Arc::new(Inner {
                store,
                host,
                credentials,
                providers: providers.into_iter().collect(),
                live: Mutex::default(),
                next_connection: AtomicU64::new(1),
            }),
        })
    }

    /// A client's line to the chat. `member` is who the host authenticated;
    /// notifications go to `out` as JSON text. Drop it when the client is
    /// gone or its token is revoked.
    pub fn connect(&self, member: ChatMember, out: mpsc::Sender<String>) -> Connection {
        Connection {
            chat: self.clone(),
            id: self.inner.next_connection.fetch_add(1, Ordering::Relaxed),
            member,
            out,
            open: Mutex::default(),
        }
    }

    /// All threads, whoever may see them.
    pub fn threads(&self) -> Result<Vec<ChatThread>, RpcError> {
        Ok(self.inner.store.threads()?)
    }

    /// Asks the members of `thread` something while `turn` runs, and waits
    /// for the answer. With `only`, no other member may allow it.
    pub async fn ask(
        &self,
        thread: &str,
        turn: &str,
        ask: Ask,
        only: Option<ChatMember>,
    ) -> Result<bool, RpcError> {
        let ended = || RpcError::failed("the turn has ended");
        let live = self.inner.live(thread);
        let id = new_id();
        // Held over both, so that the turn's end finds the request.
        let answer = live.running(|running| {
            let running = running
                .as_mut()
                .filter(|running| running.turn == turn)
                .ok_or_else(ended)?;
            let approval = ChatApproval {
                id: id.clone(),
                turn: turn.to_owned(),
                title: ask.title,
                detail: ask.detail,
                reason: ask.reason,
                state: ChatApprovalState::Pending,
                only,
                by: None,
            };
            self.inner.store.ask(thread, approval)?;
            let (answer, answered) = oneshot::channel();
            running.asked.insert(id, answer);
            Ok::<_, RpcError>(answered)
        })?;
        live.announce();
        answer.await.map_err(|_| ended())
    }

    /// Stops all running turns and waits until they have ended, at most as
    /// long as an agent gets to stop. For an orderly shutdown.
    pub async fn shut_down(&self) {
        self.stop_turns(|_, _| true).await;
    }

    /// Stops the running turns that `which` picks by their thread and their
    /// author, and waits as [`Chat::shut_down`] does. For access that was
    /// taken away.
    pub async fn stop_turns(&self, which: impl Fn(&ChatThread, &ChatMember) -> bool) {
        let live = lock(&self.inner.live).clone();
        let mut stopping = Vec::new();
        for (id, one) in live {
            let running = one.running(|running| {
                let running = running.as_ref()?;
                Some((running.turn.clone(), running.author.clone()))
            });
            let Some((turn, author)) = running else {
                continue;
            };
            // One that cannot be read is stopped too.
            let thread = self.inner.store.thread(&id);
            if thread.is_ok_and(|thread| !which(&thread, &author)) {
                continue;
            }
            one.running(|running| {
                if let Some(running) = running.as_ref().filter(|r| r.turn == turn) {
                    running.stop.send_replace(true);
                }
            });
            stopping.push((one, turn));
        }
        let ended = async {
            for (one, turn) in &stopping {
                while one.running(|r| r.as_ref().is_some_and(|r| r.turn == *turn)) {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
        };
        let _ = tokio::time::timeout(turn::STOP_GRACE + Duration::from_secs(1), ended).await;
    }
}

/// One authenticated client. Dropping it closes all it had open.
pub struct Connection {
    chat: Chat,
    id: u64,
    member: ChatMember,
    out: mpsc::Sender<String>,
    open: Mutex<HashMap<String, JoinHandle<()>>>,
}

impl Drop for Connection {
    fn drop(&mut self) {
        let open = std::mem::take(&mut *lock(&self.open));
        for (thread, stream) in open {
            stream.abort();
            leave(&self.chat.inner, &thread, self.id);
        }
    }
}

fn leave(inner: &Inner, thread: &str, connection: u64) {
    inner.live(thread).presence(|here| {
        here.remove(&connection);
    });
}

impl Connection {
    /// Whether [`Connection::call`] answers this method.
    pub fn handles(method: &str) -> bool {
        [
            ChatList::NAME,
            ChatCreate::NAME,
            ChatOpen::NAME,
            ChatClose::NAME,
            ChatSend::NAME,
            ChatQueueEdit::NAME,
            ChatQueueCancel::NAME,
            ChatQueueResume::NAME,
            ChatStop::NAME,
            ChatApprove::NAME,
            ChatPresenceSet::NAME,
        ]
        .contains(&method)
    }

    /// Answers one `chat.*` request. `chat.create` waits for git, and
    /// `chat.open` and `chat.send` may ask a CLI for its login, so do not
    /// hold up a socket's other requests for it.
    pub async fn call(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        fn read<M: Method>(params: Value) -> Result<M::Params, RpcError>
        where
            M::Params: DeserializeOwned,
        {
            serde_json::from_value(params).map_err(|e| RpcError::invalid_params(e.to_string()))
        }
        fn reply(value: impl serde::Serialize) -> Result<Value, RpcError> {
            serde_json::to_value(value).map_err(|e| RpcError::internal(e.to_string()))
        }
        match method {
            ChatList::NAME => reply(self.list()?),
            ChatCreate::NAME => reply(self.create(read::<ChatCreate>(params)?).await?),
            ChatOpen::NAME => reply(self.open(read::<ChatOpen>(params)?).await?),
            ChatClose::NAME => {
                self.close(&read::<ChatClose>(params)?.thread);
                reply(())
            }
            ChatSend::NAME => reply(self.send(read::<ChatSend>(params)?).await?),
            ChatQueueEdit::NAME => reply(self.queue_edit(&read::<ChatQueueEdit>(params)?)?),
            ChatQueueCancel::NAME => reply(self.queue_cancel(&read::<ChatQueueCancel>(params)?)?),
            ChatQueueResume::NAME => {
                reply(self.queue_resume(&read::<ChatQueueResume>(params)?.thread)?)
            }
            ChatStop::NAME => reply(self.stop(&read::<ChatStop>(params)?.thread)?),
            ChatApprove::NAME => reply(self.approve(&read::<ChatApprove>(params)?)?),
            ChatPresenceSet::NAME => reply(self.typing(&read::<ChatPresenceSet>(params)?)?),
            _ => Err(RpcError::method_not_found(method)),
        }
    }

    fn inner(&self) -> &Arc<Inner> {
        &self.chat.inner
    }

    /// The thread, if the member may do this to it. One they may not read
    /// looks like one that does not exist.
    fn thread(&self, id: &str, access: Access) -> Result<ChatThread, RpcError> {
        let thread = self.inner().store.thread(id)?;
        let host = &self.inner().host;
        if !host.allows(&self.member, &thread.project, Access::Read) {
            return Err(StoreError::NoThread.into());
        }
        if access == Access::Write && !host.allows(&self.member, &thread.project, Access::Write) {
            return Err(RpcError::failed("you may read this thread, not change it"));
        }
        Ok(thread)
    }

    fn list(&self) -> Result<Vec<ChatThread>, RpcError> {
        let mut threads = self.inner().store.threads()?;
        threads.retain(|thread| {
            self.inner()
                .host
                .allows(&self.member, &thread.project, Access::Read)
        });
        Ok(threads)
    }

    async fn create(&self, params: ChatCreateParams) -> Result<ChatThread, RpcError> {
        let inner = self.inner();
        let short = |text: Option<String>| {
            text.map(|t| t.trim().to_owned())
                .filter(|t| !t.is_empty())
                .map(|t| {
                    if t.len() > MAX_NAME || t.contains(char::is_control) {
                        Err(RpcError::invalid_params("that name is too long"))
                    } else {
                        Ok(t)
                    }
                })
                .transpose()
        };
        let (title, model) = (short(params.title)?, short(params.model)?);
        if model.as_ref().is_some_and(|m| m.starts_with('-')) {
            return Err(RpcError::invalid_params("that is not a model"));
        }
        if !inner.providers.contains_key(&params.provider) {
            return Err(RpcError::failed("this hub does not offer that agent"));
        }
        if !inner
            .host
            .allows(&self.member, &params.project, Access::Write)
        {
            return Err(RpcError::not_found("no such project"));
        }
        let tree = inner
            .host
            .create_worktree(&self.member, &params.project)
            .await?;
        Ok(inner.store.create_thread(&NewThread {
            id: new_id(),
            project: params.project,
            title: title.unwrap_or_default(),
            owner: self.member.clone(),
            provider: params.provider,
            model,
            worktree: tree.path.to_string_lossy().into_owned(),
            branch: tree.branch,
        })?)
    }

    async fn login(&self, thread: &ChatThread) -> ChatLogin {
        self.inner()
            .credentials
            .login(&thread.owner.id, thread.provider)
            .await
    }

    /// Nobody spends another member's personal subscription.
    fn can_send(&self, thread: &ChatThread, login: ChatLogin) -> bool {
        self.inner()
            .host
            .allows(&self.member, &thread.project, Access::Write)
            && (thread.owner.id == self.member.id || login != ChatLogin::Subscription)
    }

    async fn open(&self, params: ChatOpenParams) -> Result<ChatOpenResult, RpcError> {
        let thread = self.thread(&params.thread, Access::Read)?;
        let login = self.login(&thread).await;
        let after_seq = if params.after_seq > thread.last_seq {
            0
        } else {
            params.after_seq
        };
        let mut open = lock(&self.open);
        if open.len() >= MAX_OPEN && !open.contains_key(&thread.id) {
            return Err(RpcError::failed("too many open threads"));
        }
        let live = self.inner().live(&thread.id);
        live.presence(|here| {
            here.entry(self.id).or_insert_with(|| Here {
                member: self.member.clone(),
                typing_until: None,
            });
        });
        let stream = tokio::spawn(stream(
            Arc::clone(self.inner()),
            live,
            thread.id.clone(),
            thread.project.clone(),
            self.id,
            self.member.clone(),
            after_seq,
            self.out.clone(),
        ));
        if let Some(old) = open.insert(thread.id.clone(), stream) {
            old.abort();
        }
        Ok(ChatOpenResult {
            you: self.member.clone(),
            login,
            can_send: self.can_send(&thread, login),
            after_seq,
            thread,
        })
    }

    fn close(&self, thread: &str) {
        if let Some(stream) = lock(&self.open).remove(thread) {
            stream.abort();
            leave(self.inner(), thread, self.id);
        }
    }

    async fn send(&self, params: ChatSendParams) -> Result<ChatSendResult, RpcError> {
        let text = check_text(&params.text)?;
        if params.key.is_empty() || params.key.len() > MAX_NAME {
            return Err(RpcError::invalid_params("key is missing or too long"));
        }
        let thread = self.thread(&params.thread, Access::Write)?;
        let login = self.login(&thread).await;
        if !self.can_send(&thread, login) {
            return Err(RpcError::failed(format!(
                "this thread runs on {}'s personal subscription, so only they can send",
                thread.owner.name
            )));
        }
        let sent = turn::send(self.inner(), &thread.id, &self.member, &params.key, text)?;
        self.set_typing(&thread.id, false);
        Ok(sent)
    }

    fn queue_edit(&self, params: &ChatQueueEditParams) -> Result<(), RpcError> {
        let text = check_text(&params.text)?;
        let thread = self.thread(&params.thread, Access::Write)?;
        let store = &self.inner().store;
        store.edit_queued(&thread.id, &params.id, &self.member.id, text)?;
        self.inner().live(&thread.id).announce();
        Ok(())
    }

    fn queue_cancel(&self, params: &ChatQueueItemParams) -> Result<(), RpcError> {
        // Taking back one's own message needs no write access.
        let thread = self.thread(&params.thread, Access::Read)?;
        let store = &self.inner().store;
        store.cancel_queued(&thread.id, &params.id, &self.member.id)?;
        self.inner().live(&thread.id).announce();
        Ok(())
    }

    fn queue_resume(&self, thread: &str) -> Result<(), RpcError> {
        let thread = self.thread(thread, Access::Write)?;
        self.inner().store.resume_queue(&thread.id)?;
        self.inner().live(&thread.id).announce();
        Ok(turn::advance(self.inner(), &thread.id)?)
    }

    fn stop(&self, thread: &str) -> Result<(), RpcError> {
        let thread = self.thread(thread, Access::Write)?;
        self.inner().live(&thread.id).running(|running| {
            let running = running
                .as_mut()
                .ok_or_else(|| RpcError::failed("nothing is running"))?;
            running
                .stopped_by
                .get_or_insert_with(|| self.member.clone());
            running.stop.send_replace(true);
            Ok(())
        })
    }

    fn approve(&self, params: &ChatApproveParams) -> Result<ChatApproveResult, RpcError> {
        let thread = self.thread(&params.thread, Access::Write)?;
        let state = if params.allow {
            ChatApprovalState::Allowed
        } else {
            ChatApprovalState::Denied
        };
        let live = self.inner().live(&thread.id);
        let (approval, won) =
            self.inner()
                .store
                .answer(&thread.id, &params.approval, state, Some(&self.member))?;
        if won {
            // Recorded first, so an action never runs without a record of
            // who allowed it.
            live.running(|running| {
                if let Some(answer) = running
                    .as_mut()
                    .and_then(|running| running.asked.remove(&approval.id))
                {
                    let _ = answer.send(params.allow);
                }
            });
            live.announce();
        }
        Ok(ChatApproveResult { approval, won })
    }

    fn typing(&self, params: &ChatPresenceParams) -> Result<(), RpcError> {
        if !lock(&self.open).contains_key(&params.thread) {
            return Err(RpcError::failed("open the thread first"));
        }
        self.set_typing(&params.thread, params.typing);
        Ok(())
    }

    fn set_typing(&self, thread: &str, typing: bool) {
        let lapse = Duration::from_millis(CHAT_TYPING_MS);
        let live = self.inner().live(thread);
        live.presence(|here| {
            if let Some(me) = here.get_mut(&self.id) {
                me.typing_until = typing.then(|| Instant::now() + lapse);
            }
        });
        if typing {
            tokio::spawn(async move {
                tokio::time::sleep(lapse + Duration::from_millis(20)).await;
                live.presence(|_| {});
            });
        }
    }
}

/// Sends a thread's events after `seq`, and whatever comes later.
///
/// Replay and live are one loop over the store, so there is no seam between
/// them where an event could be lost or sent twice. The wake-up is
/// subscribed to before the first read; a slow client only makes its own
/// stream wait.
#[allow(clippy::too_many_arguments)]
async fn stream(
    inner: Arc<Inner>,
    live: Arc<Live>,
    thread: String,
    project: String,
    connection: u64,
    member: ChatMember,
    mut seq: u64,
    out: mpsc::Sender<String>,
) {
    let mut news = live.news.subscribe();
    let mut people = live.people.subscribe();
    people.mark_changed();
    loop {
        if !inner.host.allows(&member, &project, Access::Read) {
            break;
        }
        let events = match inner.store.events_after(&thread, seq) {
            Ok(events) => events,
            Err(error) => {
                tracing::error!(%error, "cannot read a chat thread");
                break;
            }
        };
        let presence = people
            .has_changed()
            .unwrap_or(false)
            .then(|| people.borrow_and_update().clone());
        let more = !events.is_empty();
        if more || presence.is_some() {
            seq = events.last().map_or(seq, |event| event.seq);
            let params = ChatEventParams {
                thread: thread.clone(),
                events,
                presence,
            };
            let note = Notification::new(ChatEventMsg::NAME, params);
            let text = serde_json::to_string(&note).expect("protocol types always serialize");
            if out.send(text).await.is_err() {
                break;
            }
        }
        if !more {
            tokio::select! {
                changed = news.changed() => if changed.is_err() { break },
                changed = people.changed() => {
                    if changed.is_err() { break }
                    people.mark_changed(); // sent at the top of the loop
                }
            }
        }
    }
    leave(&inner, &thread, connection);
}
