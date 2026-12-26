//! `chat.*`: threads several members share with one agent (decision 025).
//!
//! The hub owns a thread; a connection only looks at it. `chat.open` starts
//! a stream of [`ChatEventMsg`] notifications for that thread: first what
//! happened after `after_seq`, then what happens from now on. Every stored
//! event has a `seq`, 1, 2, 3 and so on per thread, without holes, so a client that
//! lost its connection opens the thread again with the last `seq` it has.
//!
//! Who a call acts for is the connection's principal. No parameter names the
//! caller, so nobody can write in someone else's name.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::methods::{Method, NotificationMethod};

/// The longest message `chat.send` and `chat.queue.edit` take, in bytes.
pub const CHAT_MAX_TEXT: usize = 64 * 1024;
/// How many messages may wait in one thread.
pub const CHAT_MAX_QUEUE: usize = 50;
/// How long a member shows as typing after the last `chat.presence`, in ms.
pub const CHAT_TYPING_MS: u64 = 6_000;

macro_rules! chat_method {
    ($(#[$doc:meta])* $name:ident, $wire:literal, $params:ty, $result:ty) => {
        $(#[$doc])*
        pub struct $name;
        impl Method for $name {
            const NAME: &'static str = $wire;
            type Params = $params;
            type Result = $result;
        }
    };
}

chat_method!(
    /// The threads the caller may read, the last active first.
    ChatList,
    "chat.list",
    (),
    Vec<ChatThread>
);
chat_method!(
    /// Makes a thread and its worktree. The caller owns it: its agent runs
    /// with the caller's own credentials.
    ChatCreate,
    "chat.create",
    ChatCreateParams,
    ChatThread
);
chat_method!(
    /// Joins a thread and streams its events to this connection. Opening an
    /// open thread again restarts the stream from the new `after_seq`.
    /// Events may arrive before this call's reply.
    ChatOpen,
    "chat.open",
    ChatOpenParams,
    ChatOpenResult
);
chat_method!(
    /// Leaves a thread. The agent keeps working.
    ChatClose,
    "chat.close",
    ChatThreadParams,
    ()
);
chat_method!(
    /// Sends a message: starts a turn, or waits in the queue.
    ChatSend,
    "chat.send",
    ChatSendParams,
    ChatSendResult
);
chat_method!(
    /// Changes a waiting message. Only its author may.
    ChatQueueEdit,
    "chat.queue.edit",
    ChatQueueEditParams,
    ()
);
chat_method!(
    /// Takes a waiting message out of the queue. Only its author may.
    ChatQueueCancel,
    "chat.queue.cancel",
    ChatQueueItemParams,
    ()
);
chat_method!(
    /// Lets a paused queue run on. A queue pauses when a turn ends in any
    /// way but `completed`: nothing starts by itself after a stop, a failure
    /// or a restart of the hub.
    ChatQueueResume,
    "chat.queue.resume",
    ChatThreadParams,
    ()
);
chat_method!(
    /// Stops the running turn. The `turn` event says when it has stopped.
    ChatStop,
    "chat.stop",
    ChatThreadParams,
    ()
);
chat_method!(
    /// Answers an approval request. The first answer counts and is recorded;
    /// a later one gets the recorded answer back with `won: false`.
    ChatApprove,
    "chat.approve",
    ChatApproveParams,
    ChatApproveResult
);
chat_method!(
    /// Says whether the caller is typing in an open thread. Repeat it while
    /// they are: it lapses after [`CHAT_TYPING_MS`].
    ChatPresenceSet,
    "chat.presence",
    ChatPresenceParams,
    ()
);

chat_method!(
    /// The projects a thread can be made for: those open on the hub, which
    /// are not those of a machine that joined it.
    ChatProjects,
    "chat.projects",
    (),
    Vec<ChatProject>
);
chat_method!(
    /// What the caller's own agents on the hub are signed in with.
    ChatLoginList,
    "chat.login.list",
    (),
    Vec<ChatLoginState>
);
chat_method!(
    /// Stores the caller's API key. No call returns it.
    ChatLoginKey,
    "chat.login.key",
    ChatLoginKeyParams,
    ()
);
chat_method!(
    /// Runs the provider's own sign-in command on the hub, in a terminal
    /// that only this connection sees ([`ChatLoginOutput`]). It ends with
    /// [`ChatLoginDone`], or with the connection.
    ChatLoginStart,
    "chat.login.start",
    ChatLoginStartParams,
    ()
);
chat_method!(
    /// Types into that terminal.
    ChatLoginInput,
    "chat.login.input",
    ChatLoginInputParams,
    ()
);
chat_method!(
    /// Ends that command.
    ChatLoginCancel,
    "chat.login.cancel",
    (),
    ()
);
chat_method!(
    /// Deletes the caller's key or sign-in from the hub, and stops the turns
    /// that use it.
    ChatLoginClear,
    "chat.login.clear",
    ChatLoginClearParams,
    ()
);

/// `chat.login.output`: what the sign-in command printed.
pub struct ChatLoginOutput;
impl NotificationMethod for ChatLoginOutput {
    const NAME: &'static str = "chat.login.output";
    type Params = ChatLoginOutputParams;
}

/// `chat.login.done`: the sign-in command ended.
pub struct ChatLoginDone;
impl NotificationMethod for ChatLoginDone {
    const NAME: &'static str = "chat.login.done";
    type Params = ChatLoginDoneParams;
}

/// `chat.event`: news of a thread this connection has open.
pub struct ChatEventMsg;
impl NotificationMethod for ChatEventMsg {
    const NAME: &'static str = "chat.event";
    type Params = ChatEventParams;
}

/// The agent behind a thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ChatProvider {
    Codex,
    Claude,
}

/// What the thread owner's agent is signed in with. Never the credential.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ChatLogin {
    /// Nothing yet, or it could not be read: turns fail until the owner
    /// signs in.
    None,
    /// An API key, billed per use. Every member with access may send.
    ApiKey,
    /// A personal subscription. Only the owner may send, so the
    /// subscription is not shared.
    Subscription,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatProject {
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatLoginState {
    pub provider: ChatProvider,
    /// Whether the hub has the provider's CLI.
    pub installed: bool,
    pub login: ChatLogin,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatLoginKeyParams {
    pub provider: ChatProvider,
    pub key: String,
}

impl std::fmt::Debug for ChatLoginKeyParams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Without the key: this may end up in a log.
        f.debug_struct("ChatLoginKeyParams")
            .field("provider", &self.provider)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatLoginStartParams {
    pub provider: ChatProvider,
    pub cols: u16,
    pub rows: u16,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatLoginInputParams {
    /// Base64.
    pub data: String,
}

impl std::fmt::Debug for ChatLoginInputParams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChatLoginInputParams")
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatLoginClearParams {
    pub provider: ChatProvider,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatLoginOutputParams {
    pub provider: ChatProvider,
    /// Base64.
    pub data: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatLoginDoneParams {
    pub provider: ChatProvider,
    /// What the caller is signed in with now.
    pub login: ChatLogin,
}

/// A member as shown next to what they did. The name is the one they had
/// then.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatMember {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatThread {
    pub id: String,
    /// The project the worktree was made from, as given to `chat.create`.
    pub project: String,
    pub title: String,
    pub owner: ChatMember,
    pub provider: ChatProvider,
    /// The provider's own default when missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model: Option<String>,
    /// The worktree's path on the hub.
    pub worktree: String,
    pub branch: String,
    #[ts(type = "number")]
    pub created_ms: u64,
    #[ts(type = "number")]
    pub updated_ms: u64,
    /// The last event's `seq`.
    #[ts(type = "number")]
    pub last_seq: u64,
    /// A turn is running.
    pub running: bool,
    /// Approval requests nobody has answered.
    pub waiting_approvals: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatCreateParams {
    pub project: String,
    pub provider: ChatProvider,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model: Option<String>,
    /// Taken from the first message when missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub title: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatThreadParams {
    pub thread: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatOpenParams {
    pub thread: String,
    /// The last `seq` the client has; 0 for the whole thread.
    #[serde(default)]
    #[ts(type = "number")]
    pub after_seq: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatOpenResult {
    pub thread: ChatThread,
    /// The caller, as others see them.
    pub you: ChatMember,
    pub login: ChatLogin,
    /// Whether the caller may send here (see [`ChatLogin::Subscription`]).
    pub can_send: bool,
    /// Where the stream starts. It is 0 when the asked `after_seq` is past
    /// the thread's end (the hub's data was replaced): drop what you have.
    #[ts(type = "number")]
    pub after_seq: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatSendParams {
    pub thread: String,
    pub text: String,
    /// Chosen by the client, new for each message. Sending the same key
    /// again after a lost reply does not send the message twice.
    pub key: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatSendResult {
    /// The message's id, in the queue and in the conversation.
    pub id: String,
    pub queued: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatQueueItemParams {
    pub thread: String,
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatQueueEditParams {
    pub thread: String,
    pub id: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatApproveParams {
    pub thread: String,
    pub approval: String,
    pub allow: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatApproveResult {
    /// The request as recorded.
    pub approval: ChatApproval,
    /// Whether this answer was the one that counted.
    pub won: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatPresenceParams {
    pub thread: String,
    pub typing: bool,
}

/// A member who has the thread open, on any number of connections.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatPresence {
    pub member: ChatMember,
    pub typing: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatEventParams {
    pub thread: String,
    /// Stored events in order; each `seq` is one more than the last.
    pub events: Vec<ChatEvent>,
    /// Everyone here now, when that changed. Not stored, so no `seq`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub presence: Option<Vec<ChatPresence>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatEvent {
    #[ts(type = "number")]
    pub seq: u64,
    #[ts(type = "number")]
    pub at_ms: u64,
    pub body: ChatEventBody,
}

/// What happened. `tool` and `approval` replace the earlier one with the
/// same id; `queue` replaces the whole queue.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum ChatEventBody {
    /// A member's message, when its turn starts, or an agent's, when it is
    /// complete. The latter replaces the text its deltas built up.
    Message {
        message: ChatMessage,
    },
    /// More text of an agent's message.
    Delta {
        turn: String,
        message: String,
        text: String,
    },
    Tool {
        tool: ChatTool,
    },
    Approval {
        approval: ChatApproval,
    },
    /// Only the latest `queue` event holds texts. Older ones are emptied, so
    /// a cancelled message does not stay in the history.
    Queue {
        items: Vec<ChatQueueItem>,
        paused: bool,
    },
    Turn {
        turn: ChatTurn,
    },
    Title {
        title: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatMessage {
    pub id: String,
    pub turn: String,
    /// The member who wrote it; missing for the agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub author: Option<ChatMember>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatQueueItem {
    pub id: String,
    pub author: ChatMember,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ChatToolStatus {
    Running,
    Done,
    Failed,
}

/// Something the agent did: a command, an edit, a search.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatTool {
    pub id: String,
    pub turn: String,
    /// The provider's name for it, such as `Bash` or `command`.
    pub name: String,
    /// One line: the command, or the file.
    pub title: String,
    pub status: ChatToolStatus,
    /// What came back, cut to 16 KB.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub output: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ChatApprovalState {
    Pending,
    Allowed,
    Denied,
    /// The turn ended, or the agent moved on, before anyone answered.
    Expired,
}

/// The agent asks before it does something.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatApproval {
    pub id: String,
    pub turn: String,
    /// What kind of action, such as `Bash` or `Edit files`.
    pub title: String,
    /// What would be done; if some was cut, it ends by saying how much: the command, or the tool's input.
    pub detail: String,
    /// Why, in the agent's words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reason: Option<String>,
    pub state: ChatApprovalState,
    /// The only member who may allow it, because it uses their access. Anyone
    /// may still deny it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub only: Option<ChatMember>,
    /// Who answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub by: Option<ChatMember>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ChatTurnState {
    Running,
    Completed,
    /// A member stopped it.
    Stopped,
    Failed,
    /// The hub went down while it ran. It is never resumed by itself.
    Interrupted,
}

/// Why a turn failed. A fixed list: provider errors can hold credentials, so
/// their text is not passed on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ChatTurnError {
    /// The provider's CLI is not installed on the hub.
    NotInstalled,
    /// The thread's owner has not signed in on the hub.
    NotSignedIn,
    /// The owner's plan or key has no usage left for now.
    UsageLimit,
    /// The message is not the owner's and the login is a subscription.
    OwnerOnly,
    /// Whoever wrote the message, or whose login the thread uses, no longer
    /// has access.
    AccessRemoved,
    /// The agent's own record of the conversation is gone. The next message
    /// starts a new one in the same worktree.
    SessionLost,
    /// Anything else.
    Provider,
}

/// One message and all the agent did for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatTurn {
    pub id: String,
    pub state: ChatTurnState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub error: Option<ChatTurnError>,
    /// Who stopped it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub stopped_by: Option<ChatMember>,
}
