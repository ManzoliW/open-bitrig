//! Whole threads through the public API, with a scripted agent.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::future::BoxFuture;
use rig_chat::provider::fake::{Fake, Step};
use rig_chat::provider::{Ask, End, ToolUpdate};
use rig_chat::{Access, Chat, Connection, Credentials, Home, Host, Store, Worktree};
use rig_proto::chat::*;
use rig_proto::rpc::RpcError;
use serde_json::{Value, json};
use tokio::sync::{Semaphore, mpsc};

/// Ann and Bea may write to `/p`, Rob may read it, Eve may do nothing.
#[derive(Default)]
struct TestHost {
    trees: AtomicUsize,
    revoked: Mutex<Vec<String>>,
}

impl Host for TestHost {
    fn allows(&self, member: &ChatMember, project: &str, access: Access) -> bool {
        project == "/p"
            && !self.revoked.lock().unwrap().contains(&member.id)
            && match member.id.as_str() {
                "ann" | "bea" => true,
                "rob" => access == Access::Read,
                _ => false,
            }
    }

    fn create_worktree<'a>(
        &'a self,
        _member: &'a ChatMember,
        _project: &'a str,
    ) -> BoxFuture<'a, Result<Worktree, RpcError>> {
        let n = self.trees.fetch_add(1, Ordering::Relaxed);
        Box::pin(async move {
            Ok(Worktree {
                path: format!("/trees/{n}").into(),
                branch: format!("rig/chat-{n}"),
            })
        })
    }
}

/// Every member's login, and who was asked for.
struct TestLogins {
    logins: Mutex<HashMap<String, ChatLogin>>,
}

impl Credentials for TestLogins {
    fn home(&self, member: &str, _provider: ChatProvider) -> std::io::Result<Home> {
        Ok(Home {
            env: vec![("LOGIN_OF".into(), member.into())],
            remove_env: Vec::new(),
            secrets: vec![format!("key-of-{member}")],
        })
    }

    fn login<'a>(&'a self, member: &'a str, _provider: ChatProvider) -> BoxFuture<'a, ChatLogin> {
        let login = self.logins.lock().unwrap().get(member).copied();
        Box::pin(async move { login.unwrap_or(ChatLogin::None) })
    }
}

struct World {
    chat: Chat,
    host: Arc<TestHost>,
    logins: Arc<TestLogins>,
    agent: Arc<Fake>,
}

impl World {
    fn new(scripts: impl IntoIterator<Item = Vec<Step>>) -> Self {
        let store = Store::from_connection(rusqlite::Connection::open_in_memory().unwrap());
        Self::with_store(store.unwrap(), scripts)
    }

    fn with_store(store: Store, scripts: impl IntoIterator<Item = Vec<Step>>) -> Self {
        let host = Arc::new(TestHost::default());
        let logins = Arc::new(TestLogins {
            logins: Mutex::new(
                ["ann", "bea"]
                    .map(|m| (m.to_owned(), ChatLogin::ApiKey))
                    .into(),
            ),
        });
        let agent = Fake::new(scripts);
        let chat = Chat::new(
            store,
            Arc::clone(&host) as _,
            Arc::clone(&logins) as _,
            [(ChatProvider::Codex, Arc::clone(&agent) as _)],
        )
        .unwrap();
        Self {
            chat,
            host,
            logins,
            agent,
        }
    }

    fn client(&self, id: &str) -> Client {
        self.client_with_room(id, 1024)
    }

    fn client_with_room(&self, id: &str, room: usize) -> Client {
        let (out, inbox) = mpsc::channel(room);
        let name = id[..1].to_uppercase() + &id[1..];
        Client {
            line: self.chat.connect(
                ChatMember {
                    id: id.into(),
                    name,
                },
                out,
            ),
            inbox,
            events: Vec::new(),
            presence: Vec::new(),
        }
    }
}

struct Client {
    line: Connection,
    inbox: mpsc::Receiver<String>,
    events: Vec<ChatEvent>,
    presence: Vec<ChatPresence>,
}

impl Client {
    async fn call(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        assert!(Connection::handles(method));
        self.line.call(method, params).await
    }

    async fn ok(&self, method: &str, params: Value) -> Value {
        self.call(method, params).await.unwrap()
    }

    async fn create(&self) -> String {
        let thread = self
            .ok("chat.create", json!({"project":"/p","provider":"codex"}))
            .await;
        thread["id"].as_str().unwrap().to_owned()
    }

    async fn open(&self, thread: &str, after_seq: u64) -> ChatOpenResult {
        let result = self
            .ok("chat.open", json!({"thread":thread,"after_seq":after_seq}))
            .await;
        serde_json::from_value(result).unwrap()
    }

    async fn send(&self, thread: &str, text: &str) -> ChatSendResult {
        let result = self
            .ok(
                "chat.send",
                json!({"thread":thread,"text":text,"key":format!("k-{text}")}),
            )
            .await;
        serde_json::from_value(result).unwrap()
    }

    /// Reads one notification.
    async fn read(&mut self) {
        let text = tokio::time::timeout(Duration::from_secs(20), self.inbox.recv())
            .await
            .expect("no event came")
            .expect("the stream closed");
        let note: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(note["method"], "chat.event");
        let params: ChatEventParams = serde_json::from_value(note["params"].clone()).unwrap();
        self.events.extend(params.events);
        if let Some(presence) = params.presence {
            self.presence = presence;
        }
    }

    /// Reads until `find` finds what it looks for.
    async fn until<T>(&mut self, find: impl Fn(&Self) -> Option<T>) -> T {
        loop {
            if let Some(found) = find(self) {
                return found;
            }
            self.read().await;
        }
    }

    async fn until_turns_ended(&mut self, count: usize) -> Vec<ChatTurn> {
        self.until(|c| {
            let ended: Vec<ChatTurn> = c
                .events
                .iter()
                .filter_map(|e| match &e.body {
                    ChatEventBody::Turn { turn } if turn.state != ChatTurnState::Running => {
                        Some(turn.clone())
                    }
                    _ => None,
                })
                .collect();
            (ended.len() >= count).then_some(ended)
        })
        .await
    }

    async fn until_asked(&mut self) -> ChatApproval {
        self.until(|c| {
            c.events.iter().rev().find_map(|e| match &e.body {
                ChatEventBody::Approval { approval }
                    if approval.state == ChatApprovalState::Pending =>
                {
                    Some(approval.clone())
                }
                _ => None,
            })
        })
        .await
    }

    /// `author: text` of each message, `agent` for the agent.
    fn said(&self) -> Vec<String> {
        self.events
            .iter()
            .filter_map(|e| match &e.body {
                ChatEventBody::Message { message } => Some(format!(
                    "{}: {}",
                    message.author.as_ref().map_or("agent", |a| &a.name),
                    message.text
                )),
                _ => None,
            })
            .collect()
    }

    fn queue(&self) -> (Vec<ChatQueueItem>, bool) {
        self.events
            .iter()
            .rev()
            .find_map(|e| match &e.body {
                ChatEventBody::Queue { items, paused } => Some((items.clone(), *paused)),
                _ => None,
            })
            .unwrap_or_default()
    }

    fn assert_no_holes(&self, after: u64) {
        let seqs: Vec<u64> = self.events.iter().map(|e| e.seq).collect();
        let expected: Vec<u64> = (after + 1..=after + seqs.len() as u64).collect();
        assert_eq!(seqs, expected);
    }
}

fn message(text: &str) -> Step {
    Step::Message("m".into(), text.into())
}

fn ask(id: &str) -> (String, Ask) {
    (
        id.into(),
        Ask {
            title: "Bash".into(),
            detail: "rm -rf build".into(),
            reason: None,
        },
    )
}

fn asking(id: &str) -> Step {
    let (id, ask) = ask(id);
    Step::Ask(id, ask)
}

#[tokio::test]
async fn two_members_share_a_thread_and_the_agent_knows_who_talks() {
    let world = World::new([vec![message("Hi Ann")], vec![message("Hi Bea")]]);
    let (mut ann, mut bea) = (world.client("ann"), world.client("bea"));
    let thread = ann.create().await;
    ann.open(&thread, 0).await;
    let opened = bea.open(&thread, 0).await;
    assert_eq!(opened.you.name, "Bea");
    assert!(opened.can_send);
    ann.send(&thread, "Hello").await;
    ann.until_turns_ended(1).await;
    bea.send(&thread, "Me too").await;
    let said = [
        "Ann: Hello",
        "agent: Hi Ann",
        "Bea: Me too",
        "agent: Hi Bea",
    ];
    for client in [&mut ann, &mut bea] {
        client.until_turns_ended(2).await;
        assert_eq!(client.said(), said);
        client.assert_no_holes(0);
    }
    let turns = world.agent.turns();
    assert_eq!(turns[0].prompt, "[Ann] Hello");
    assert_eq!(turns[1].prompt, "[Bea] Me too");
    // Bea's turn too runs with the login of the thread's owner.
    assert!(turns.iter().all(|t| t.home.env[0].1 == "ann"));
    let list = bea.ok("chat.list", Value::Null).await;
    assert_eq!(list[0]["title"], "Hello");
    assert_eq!(list[0]["running"], false);
}

#[tokio::test]
async fn reopening_mid_stream_loses_and_repeats_nothing() {
    let words: Vec<Step> = (0..400)
        .map(|n| Step::Message(format!("m{n}"), format!("{n}")))
        .collect();
    let world = World::new([words]);
    let ann = world.client("ann");
    let thread = ann.create().await;
    ann.send(&thread, "go").await;
    // A client whose connection drops again and again, with a tiny buffer.
    let mut events: Vec<ChatEvent> = Vec::new();
    let mut connections = 0;
    let done = |events: &[ChatEvent]| {
        matches!(events.last().map(|e| &e.body), Some(ChatEventBody::Turn { turn })
            if turn.state == ChatTurnState::Completed)
    };
    while !done(&events) {
        connections += 1;
        let mut bea = world.client_with_room("bea", 1);
        let after = events.last().map_or(0, |e| e.seq);
        assert_eq!(bea.open(&thread, after).await.after_seq, after);
        for _ in 0..3 {
            bea.read().await;
            if done(&bea.events) {
                break;
            }
        }
        events.append(&mut bea.events);
    }
    assert!(connections > 1);
    let seqs: Vec<u64> = events.iter().map(|e| e.seq).collect();
    assert_eq!(seqs, (1..=seqs.len() as u64).collect::<Vec<_>>());
    let mut late = world.client("bea");
    late.open(&thread, 0).await;
    late.until_turns_ended(1).await;
    assert_eq!(late.events, events, "a late reader sees the same history");
}

#[tokio::test]
async fn a_seq_from_the_future_starts_over() {
    let world = World::new([]);
    let mut ann = world.client("ann");
    let thread = ann.create().await;
    ann.send(&thread, "go").await;
    assert_eq!(ann.open(&thread, 999).await.after_seq, 0);
    ann.until_turns_ended(1).await;
    ann.assert_no_holes(0);
}

#[tokio::test]
async fn messages_wait_their_turn_and_only_authors_change_them() {
    let gate = Arc::new(Semaphore::new(0));
    let world = World::new([vec![Step::Gate(Arc::clone(&gate))]]);
    let (mut ann, bea) = (world.client("ann"), world.client("bea"));
    let thread = ann.create().await;
    ann.open(&thread, 0).await;
    assert!(!ann.send(&thread, "first").await.queued);
    let second = bea.send(&thread, "second").await;
    let third = ann.send(&thread, "third").await;
    let fourth = bea.send(&thread, "fourth").await;
    assert!(second.queued && third.queued && fourth.queued);
    ann.until(|c| (c.queue().0.len() == 3).then_some(())).await;
    assert_eq!(world.agent.turns().len(), 1);

    let edit = json!({"thread":thread,"id":second.id,"text":"second, better"});
    let refused = ann.call("chat.queue.edit", edit.clone()).await;
    assert!(refused.unwrap_err().message.contains("author"));
    let cancel = json!({"thread":thread,"id":fourth.id});
    assert!(ann.call("chat.queue.cancel", cancel.clone()).await.is_err());
    bea.ok("chat.queue.edit", edit).await;
    bea.ok("chat.queue.cancel", cancel).await;

    gate.add_permits(1);
    ann.until_turns_ended(3).await;
    let users: Vec<_> = ann
        .said()
        .into_iter()
        .filter(|s| !s.starts_with("agent"))
        .collect();
    assert_eq!(users, ["Ann: first", "Bea: second, better", "Ann: third"]);
}

#[tokio::test]
async fn a_lost_reply_does_not_send_twice() {
    let world = World::new([]);
    let mut ann = world.client("ann");
    let thread = ann.create().await;
    ann.open(&thread, 0).await;
    let first = ann.send(&thread, "once").await;
    ann.until_turns_ended(1).await;
    assert_eq!(ann.send(&thread, "once").await.id, first.id);
    assert_eq!(world.agent.turns().len(), 1);
}

#[tokio::test]
async fn stopping_ends_the_turn_and_holds_the_queue() {
    let world = World::new([vec![
        Step::Text("m".into(), "half a sen".into()),
        Step::UntilStopped,
    ]]);
    let (mut ann, bea) = (world.client("ann"), world.client("bea"));
    let thread = ann.create().await;
    ann.open(&thread, 0).await;
    let none = ann.call("chat.stop", json!({"thread":thread})).await;
    assert_eq!(none.unwrap_err().message, "nothing is running");
    ann.send(&thread, "work").await;
    ann.send(&thread, "next").await;
    ann.until(|c| {
        c.events
            .iter()
            .any(|e| matches!(e.body, ChatEventBody::Delta { .. }))
            .then_some(())
    })
    .await;
    bea.ok("chat.stop", json!({"thread":thread})).await;
    let turn = ann.until_turns_ended(1).await.remove(0);
    assert_eq!(turn.state, ChatTurnState::Stopped);
    assert_eq!(turn.stopped_by.unwrap().name, "Bea");
    assert_eq!(ann.said(), ["Ann: work", "agent: half a sen"]);
    ann.until(|c| c.queue().1.then_some(())).await;
    assert_eq!(world.agent.turns().len(), 1, "nothing starts by itself");
    ann.ok("chat.queue.resume", json!({"thread":thread})).await;
    ann.until_turns_ended(2).await;
    assert_eq!(world.agent.turns()[1].prompt, "[Ann] next");
}

#[tokio::test]
async fn an_agent_that_ignores_a_stop_is_killed() {
    let world = World::new([vec![Step::Deaf]]);
    let mut ann = world.client("ann");
    let thread = ann.create().await;
    ann.open(&thread, 0).await;
    ann.send(&thread, "work").await;
    ann.ok("chat.stop", json!({"thread":thread})).await;
    let turn = ann.until_turns_ended(1).await.remove(0);
    assert_eq!(turn.state, ChatTurnState::Stopped);
}

#[tokio::test]
async fn the_first_answer_to_an_approval_wins() {
    let world = World::new([vec![asking("1")], vec![asking("1")]]);
    let (mut ann, mut bea) = (world.client("ann"), world.client("bea"));
    let thread = ann.create().await;
    ann.open(&thread, 0).await;
    bea.open(&thread, 0).await;
    for (allow, outcome) in [(true, "allowed"), (false, "denied")] {
        ann.events.clear();
        bea.events.clear();
        ann.send(&thread, outcome).await;
        let approval = ann.until_asked().await;
        assert_eq!(bea.until_asked().await, approval);
        assert_eq!(approval.detail, "rm -rf build");
        let list = ann.ok("chat.list", Value::Null).await;
        assert_eq!(list[0]["waiting_approvals"], 1);
        let answer = |allow: bool| json!({"thread":thread,"approval":approval.id,"allow":allow});
        let won = bea.ok("chat.approve", answer(allow)).await;
        assert_eq!(won["won"], true);
        let late = ann.ok("chat.approve", answer(!allow)).await;
        assert_eq!(late["won"], false);
        assert_eq!(late["approval"]["state"], outcome);
        assert_eq!(late["approval"]["by"]["name"], "Bea");
        ann.until_turns_ended(1).await;
        assert_eq!(ann.said().last().unwrap(), &format!("agent: {outcome}"));
    }
}

#[tokio::test]
async fn open_questions_expire_with_their_turn_or_when_withdrawn() {
    let (id, question) = ask("1");
    let world = World::new([
        vec![
            Step::AskOnly(id, question),
            Step::Withdraw("1".into()),
            message("moved on"),
        ],
        vec![asking("1")],
    ]);
    let mut ann = world.client("ann");
    let thread = ann.create().await;
    ann.open(&thread, 0).await;
    ann.send(&thread, "one").await;
    ann.until_turns_ended(1).await;
    ann.events.clear();
    ann.send(&thread, "two").await;
    let approval = ann.until_asked().await;
    ann.ok("chat.stop", json!({"thread":thread})).await;
    ann.until_turns_ended(1).await;
    let late = ann
        .ok(
            "chat.approve",
            json!({"thread":thread,"approval":approval.id,"allow":true}),
        )
        .await;
    assert_eq!(late["won"], false);
    assert_eq!(late["approval"]["state"], "expired");
    let list = ann.ok("chat.list", Value::Null).await;
    assert_eq!(list[0]["waiting_approvals"], 0);
}

#[tokio::test]
async fn after_a_restart_a_running_turn_is_interrupted_and_not_resumed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hub.db");
    let world = World::with_store(
        Store::open(&path).unwrap(),
        [vec![Step::Session("session-1".into()), asking("1")]],
    );
    let mut ann = world.client("ann");
    let thread = ann.create().await;
    ann.open(&thread, 0).await;
    ann.send(&thread, "work").await;
    ann.send(&thread, "waiting").await;
    ann.until_asked().await;
    ann.until(|c| (c.queue().0.len() == 1).then_some(())).await;
    let seen = ann.events.last().unwrap().seq;

    // A second hub on a copy of the file, as after a crash.
    let copy = dir.path().join("after.db");
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute("VACUUM INTO ?1", [copy.to_str().unwrap()])
        .unwrap();
    let world = World::with_store(Store::open(&copy).unwrap(), [vec![message("back")]]);
    let mut ann = world.client("ann");
    ann.open(&thread, seen).await;
    let turn = ann.until_turns_ended(1).await.remove(0);
    assert_eq!(turn.state, ChatTurnState::Interrupted);
    ann.assert_no_holes(seen);
    assert!(ann.events.iter().any(|e| matches!(&e.body,
        ChatEventBody::Approval { approval } if approval.state == ChatApprovalState::Expired)));
    ann.until(|c| c.queue().1.then_some(())).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(world.agent.turns().is_empty(), "nothing runs by itself");

    ann.ok("chat.queue.resume", json!({"thread":thread})).await;
    ann.until_turns_ended(2).await;
    let turn = &world.agent.turns()[0];
    assert_eq!(turn.prompt, "[Ann] waiting");
    assert_eq!(turn.session.as_deref(), Some("session-1"));
}

#[tokio::test]
async fn nobody_spends_anothers_subscription() {
    let gate = Arc::new(Semaphore::new(0));
    let world = World::new([vec![Step::Gate(Arc::clone(&gate))]]);
    let (mut ann, bea) = (world.client("ann"), world.client("bea"));
    let thread = ann.create().await;
    ann.open(&thread, 0).await;
    ann.send(&thread, "mine").await;
    // Bea's message is waiting when Ann's login turns into a subscription.
    bea.send(&thread, "from bea").await;
    world
        .logins
        .logins
        .lock()
        .unwrap()
        .insert("ann".into(), ChatLogin::Subscription);
    let opened = bea.open(&thread, 0).await;
    assert_eq!(
        (opened.login, opened.can_send),
        (ChatLogin::Subscription, false)
    );
    let refused = bea
        .call("chat.send", json!({"thread":thread,"text":"x","key":"x"}))
        .await;
    assert!(refused.unwrap_err().message.contains("Ann's personal"));
    gate.add_permits(1);
    let turns = ann.until_turns_ended(2).await;
    assert_eq!(turns[1].error, Some(ChatTurnError::OwnerOnly));
    assert_eq!(world.agent.turns().len(), 1, "it never reached the agent");
    // Ann herself still can.
    ann.send(&thread, "mine again").await;
    ann.until_turns_ended(3).await;
    assert_eq!(world.agent.turns().len(), 2);
}

#[tokio::test]
async fn presence_and_typing_are_told_and_not_stored() {
    let world = World::new([]);
    let mut ann = world.client("ann");
    let thread = ann.create().await;
    ann.open(&thread, 0).await;
    let here = |c: &Client, want: &[(&str, bool)]| {
        let now: Vec<_> = c
            .presence
            .iter()
            .map(|p| (p.member.name.as_str(), p.typing))
            .collect();
        (now == want).then_some(())
    };
    ann.until(|c| here(c, &[("Ann", false)])).await;
    let bea = world.client("bea");
    let bea_again = world.client("bea");
    let typing = json!({"thread":thread,"typing":true});
    assert!(bea.call("chat.presence", typing.clone()).await.is_err());
    bea.open(&thread, 0).await;
    bea_again.open(&thread, 0).await;
    ann.until(|c| here(c, &[("Ann", false), ("Bea", false)]))
        .await;
    bea.ok("chat.presence", typing).await;
    ann.until(|c| here(c, &[("Ann", false), ("Bea", true)]))
        .await;
    drop(bea);
    ann.until(|c| here(c, &[("Ann", false), ("Bea", false)]))
        .await;
    bea_again.ok("chat.close", json!({"thread":thread})).await;
    ann.until(|c| here(c, &[("Ann", false)])).await;
    assert!(ann.events.is_empty());
}

#[tokio::test]
async fn typing_lapses_by_itself() {
    let world = World::new([]);
    let mut ann = world.client("ann");
    let thread = ann.create().await;
    ann.open(&thread, 0).await;
    ann.ok("chat.presence", json!({"thread":thread,"typing":true}))
        .await;
    ann.until(|c| c.presence.first()?.typing.then_some(()))
        .await;
    ann.until(|c| (!c.presence.first()?.typing).then_some(()))
        .await;
}

#[tokio::test]
async fn access_is_checked_on_every_call_and_while_streaming() {
    let world = World::new([]);
    let (ann, rob, eve) = (
        world.client("ann"),
        world.client("rob"),
        world.client("eve"),
    );
    let thread = ann.create().await;
    let send = json!({"thread":thread,"text":"x","key":"x"});
    let new = json!({"project":"/p","provider":"codex"});
    assert_eq!(eve.ok("chat.list", Value::Null).await, json!([]));
    for method in ["chat.open", "chat.send", "chat.stop", "chat.queue.resume"] {
        let error = eve.call(method, send.clone()).await.unwrap_err();
        assert_eq!(error.message, "no such thread");
    }
    assert!(eve.call("chat.create", new.clone()).await.is_err());

    assert!(!rob.open(&thread, 0).await.can_send);
    assert!(rob.call("chat.send", send.clone()).await.is_err());
    assert!(rob.call("chat.create", new).await.is_err());
    let approve = json!({"thread":thread,"approval":"a","allow":true});
    let error = rob.call("chat.approve", approve).await.unwrap_err();
    assert!(error.message.contains("read this thread"));
    assert_eq!(world.host.trees.load(Ordering::Relaxed), 1);

    // Taken away while the thread is open: the stream ends.
    let mut bea = world.client("bea");
    bea.open(&thread, 0).await;
    bea.until(|c| (c.presence.len() == 2).then_some(())).await;
    world.host.revoked.lock().unwrap().push("bea".into());
    ann.send(&thread, "in private").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(bea.inbox.try_recv().is_err());
    assert!(bea.events.is_empty());
}

#[tokio::test]
async fn credentials_do_not_reach_the_thread() {
    let key = "sk-ant-api03-0123456789abcdefghij";
    let world = World::new([vec![
        Step::Text("m".into(), "It is key-of".into()),
        Step::Text("m".into(), "-ann and sk-ant-api03-01234".into()),
        Step::Text("m".into(), "56789abcdefghij.".into()),
        Step::Tool(ToolUpdate {
            id: "t".into(),
            name: "Bash".into(),
            title: format!("echo {key}"),
            status: ChatToolStatus::Done,
            output: Some(format!("KEY={key}\n{}", "x".repeat(100_000))),
        }),
        Step::Message("n".into(), "key-of-ann".into()),
    ]]);
    let mut ann = world.client("ann");
    let thread = ann.create().await;
    ann.open(&thread, 0).await;
    ann.send(&thread, "print the key").await;
    ann.until_turns_ended(1).await;
    let all = serde_json::to_string(&ann.events).unwrap();
    assert!(!all.contains("key-of-ann") && !all.contains("0123456789"));
    assert!(all.contains("[hidden]") && all.contains("more bytes are not shown"));
    assert!(all.len() < 40_000);
}

#[tokio::test]
async fn a_failing_or_crashing_agent_does_not_take_the_thread_along() {
    let world = World::new([
        vec![Step::Panic],
        vec![
            Step::Session("s".into()),
            Step::End(End::Failed(ChatTurnError::SessionLost)),
        ],
        vec![message("fine")],
    ]);
    let mut ann = world.client("ann");
    let thread = ann.create().await;
    ann.open(&thread, 0).await;
    for (n, error) in [
        Some(ChatTurnError::Provider),
        Some(ChatTurnError::SessionLost),
        None,
    ]
    .into_iter()
    .enumerate()
    {
        ann.send(&thread, &format!("try {n}")).await;
        assert_eq!(ann.until_turns_ended(n + 1).await[n].error, error);
    }
    assert_eq!(
        world.agent.turns()[2].session,
        None,
        "a lost session is let go"
    );
}

#[tokio::test]
async fn shutting_down_stops_what_runs() {
    let world = World::new([vec![Step::UntilStopped]]);
    let mut ann = world.client("ann");
    let thread = ann.create().await;
    ann.open(&thread, 0).await;
    ann.send(&thread, "work").await;
    world.chat.shut_down().await;
    let turn = ann.until_turns_ended(1).await.remove(0);
    assert_eq!(
        (turn.state, turn.stopped_by),
        (ChatTurnState::Stopped, None)
    );
}

#[tokio::test]
async fn bad_input_is_refused() {
    let world = World::new([]);
    let ann = world.client("ann");
    let thread = ann.create().await;
    for (method, params) in [
        ("chat.send", json!({"thread":thread,"text":"  ","key":"k"})),
        (
            "chat.send",
            json!({"thread":thread,"text":"x".repeat(CHAT_MAX_TEXT + 1),"key":"k"}),
        ),
        ("chat.send", json!({"thread":thread,"text":"x","key":""})),
        ("chat.send", json!({"thread":"nope","text":"x","key":"k"})),
        ("chat.create", json!({"project":"/p","provider":"claude"})),
        (
            "chat.create",
            json!({"project":"/p","provider":"codex","model":"--evil"}),
        ),
        ("chat.open", json!({})),
    ] {
        assert!(ann.call(method, params.clone()).await.is_err(), "{method}");
    }
    assert!(!Connection::handles("codex.start"));
    assert!(world.agent.turns().is_empty());
}

#[tokio::test]
async fn a_removed_members_turn_stops_and_their_waiting_message_does_not_run() {
    let world = World::new([vec![Step::UntilStopped]]);
    let (mut ann, bea) = (world.client("ann"), world.client("bea"));
    let thread = ann.create().await;
    ann.open(&thread, 0).await;
    bea.send(&thread, "work").await;
    bea.send(&thread, "more").await;
    while world.agent.turns().is_empty() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    world.host.revoked.lock().unwrap().push("bea".into());
    world.chat.stop_turns(|_, author| author.id == "bea").await;
    let ended = ann.until_turns_ended(1).await;
    assert_eq!(ended[0].state, ChatTurnState::Stopped);
    // The queue waits; whoever lets it go on does not run it for Bea.
    ann.ok("chat.queue.resume", json!({"thread":thread})).await;
    let ended = ann.until_turns_ended(2).await;
    assert_eq!(ended[1].error, Some(ChatTurnError::AccessRemoved));
    assert_eq!(world.agent.turns().len(), 1);
}

#[tokio::test]
async fn a_request_for_one_members_access_is_theirs_to_allow() {
    let world = World::new([vec![Step::UntilStopped]]);
    let (mut ann, bea) = (world.client("ann"), world.client("bea"));
    let thread = ann.create().await;
    ann.open(&thread, 0).await;
    ann.send(&thread, "run it").await;
    let turn = ann
        .until(|c| {
            c.events.iter().find_map(|e| match &e.body {
                ChatEventBody::Turn { turn } => Some(turn.id.clone()),
                _ => None,
            })
        })
        .await;
    let only = ChatMember {
        id: "ann".into(),
        name: "Ann".into(),
    };
    let ask = || ask("x").1;
    let first = {
        let (chat, thread, turn, only) = (
            world.chat.clone(),
            thread.clone(),
            turn.clone(),
            only.clone(),
        );
        let ask = ask();
        tokio::spawn(async move { chat.ask(&thread, &turn, ask, Some(only)).await })
    };
    let asked = ann.until_asked().await;
    assert_eq!(asked.only.as_ref(), Some(&only));
    let answer = |allow| json!({"thread":thread,"approval":asked.id,"allow":allow});
    let refused = bea.call("chat.approve", answer(true)).await.unwrap_err();
    assert!(refused.message.contains("only Ann"), "{refused:?}");
    ann.ok("chat.approve", answer(true)).await;
    assert!(first.await.unwrap().unwrap());

    // Asked while the turn ends: the answer is an error, not a yes.
    let (chat, thread2, turn2, ask2) = (world.chat.clone(), thread.clone(), turn.clone(), ask());
    let second = tokio::spawn(async move { chat.ask(&thread2, &turn2, ask2, None).await });
    ann.until(|c| {
        let open = c.events.iter().filter(|e| {
            matches!(&e.body, ChatEventBody::Approval { approval }
                if approval.state == ChatApprovalState::Pending)
        });
        (open.count() == 2).then_some(())
    })
    .await;
    ann.ok("chat.stop", json!({"thread":thread})).await;
    assert!(second.await.unwrap().is_err());
    assert!(world.chat.ask(&thread, &turn, ask(), None).await.is_err());
}
