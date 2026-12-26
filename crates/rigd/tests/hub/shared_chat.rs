//! Decision 027 on a real hub: who may use the shared chat, signing in to
//! the agents, and what those agents may do with the members' machines.

use std::collections::HashMap;
#[cfg(unix)]
use std::path::PathBuf;
use std::sync::Arc;

use futures_util::future::BoxFuture;
use rig_chat::provider::fake::{Fake, Step};
use rig_chat::provider::{End, Provider, Turn, TurnIo, Update};
use rig_chat::{CredentialHomes, Programs};
use rig_core::auth::{MCP_TOKEN_ENV, MCP_URL_ENV};
use rig_proto::chat::*;
use rig_proto::rpc::Notification;
use rigd::chat::ChatSetup;
use rmcp::ServiceExt;
use rmcp::model::CallToolRequestParams;
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedReceiver;

use super::common::git;
use super::*;

fn no_programs() -> Programs {
    Programs {
        codex: "codex-not-here".into(),
        claude: "claude-not-here".into(),
    }
}

fn setup(programs: Programs, claude: Arc<dyn Provider>) -> ChatSetup {
    ChatSetup {
        programs,
        providers: vec![(ChatProvider::Claude, claude)],
    }
}

/// A hub whose Claude Code is `claude`, with the project `repo` open.
async fn chat_hub(programs: Programs, claude: Arc<dyn Provider>, repo: &Path) -> Hub {
    let hub = found(start_hub(|s| s.with_chat(setup(programs, claude))).await).await;
    hub.open(repo).await;
    hub
}

/// Someone's client, and what it was told of the threads it opened.
struct Talk {
    client: Client,
    notes: UnboundedReceiver<Notification>,
    events: Vec<ChatEvent>,
}

impl Talk {
    fn new(client: Client) -> Self {
        Self {
            notes: client.take_notifications().unwrap(),
            client,
            events: Vec::new(),
        }
    }

    async fn project(&self) -> String {
        self.client.call::<ChatProjects>(()).await.unwrap()[0]
            .path
            .clone()
    }

    async fn create(&self) -> ChatThread {
        let params = json!({"project": self.project().await, "provider": "claude"});
        let made = self.client.call_raw("chat.create", params).await.unwrap();
        serde_json::from_value(made).unwrap()
    }

    async fn open(&self, thread: &str) -> ChatOpenResult {
        let after_seq = self.events.last().map_or(0, |e| e.seq);
        let thread = thread.to_owned();
        let params = ChatOpenParams { thread, after_seq };
        self.client.call::<ChatOpen>(params).await.unwrap()
    }

    async fn send(&self, thread: &str, text: &str) -> Result<ChatSendResult, ClientError> {
        let params = json!({"thread": thread, "text": text, "key": text});
        let sent = self.client.call_raw("chat.send", params).await?;
        Ok(serde_json::from_value(sent).unwrap())
    }

    async fn until<T>(&mut self, what: &str, check: impl Fn(&[ChatEvent]) -> Option<T>) -> T {
        loop {
            if let Some(found) = check(&self.events) {
                return found;
            }
            let note = tokio::time::timeout(WAIT, self.notes.recv())
                .await
                .unwrap_or_else(|_| panic!("never saw {what} in {:?}", self.events))
                .expect("the connection is open");
            if note.method == ChatEventMsg::NAME {
                let news: ChatEventParams = serde_json::from_value(note.params).unwrap();
                self.events.extend(news.events);
            }
        }
    }

    async fn ended(&mut self, count: usize) -> ChatTurn {
        self.until("the turn's end", |events| {
            let mut ended = events.iter().filter_map(|e| match &e.body {
                ChatEventBody::Turn { turn } if turn.state != ChatTurnState::Running => Some(turn),
                _ => None,
            });
            ended.nth(count - 1).cloned()
        })
        .await
    }

    async fn asked(&mut self) -> ChatApproval {
        self.until("a question", |events| {
            events.iter().find_map(|e| match &e.body {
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

    async fn approve(&self, thread: &str, id: &str, allow: bool) -> Result<Value, ClientError> {
        let params = json!({"thread": thread, "approval": id, "allow": allow});
        self.client.call_raw("chat.approve", params).await
    }

    /// `author: text` of each message; the agent's without an author.
    fn said(&self) -> Vec<String> {
        let messages = self.events.iter().filter_map(|e| match &e.body {
            ChatEventBody::Message { message } => Some(message),
            _ => None,
        });
        messages
            .map(|m| match &m.author {
                Some(author) => format!("{}: {}", author.name, m.text),
                None => m.text.clone(),
            })
            .collect()
    }

    fn no_holes(&self) {
        for (n, event) in self.events.iter().enumerate() {
            assert_eq!(event.seq, n as u64 + 1);
        }
    }
}

fn says(text: &str) -> Step {
    Step::Message("m".into(), text.into())
}

#[tokio::test]
async fn members_share_threads_of_open_projects_only() {
    let repo = test_repo();
    let agent = Fake::new([vec![says("Hello Ana")]]);
    let hub = chat_hub(no_programs(), agent.clone(), repo.path()).await;
    let ana = hub.member("Ana").await;
    let mut ana = Talk::new(hub.signed_in(&ana.token).await);
    let closed = test_repo();
    refused(
        ana.client
            .call_raw(
                "chat.create",
                json!({"project": closed.path(), "provider": "claude"}),
            )
            .await,
        code::NOT_FOUND,
    );
    let thread = ana.create().await;
    assert!(thread.branch.starts_with("rig/chat-"), "{}", thread.branch);
    assert!(Path::new(&thread.worktree).join("README.md").is_file());

    // The hub's own programs act for whoever made the organization.
    let mut olga = Talk::new(local(&hub.server).await);
    assert_eq!(olga.open(&thread.id).await.you.name, "Olga");
    ana.open(&thread.id).await;
    ana.send(&thread.id, "Hi").await.unwrap();
    for talk in [&mut ana, &mut olga] {
        talk.ended(1).await;
        assert_eq!(talk.said(), ["Ana: Hi", "Hello Ana"]);
        talk.no_holes();
    }
    // Builds from the hub may use the thread's folder.
    let schemes = json!({"path": thread.worktree});
    let result = ana.client.call_raw("project.audit", schemes).await;
    assert!(!matches!(result, Err(ClientError::Rpc(e)) if e.code == code::FORBIDDEN));

    let path = repo.path().to_string_lossy().into_owned();
    let close = ProjectPathParams { path };
    hub.local.call::<ProjectClose>(close).await.unwrap();
    assert!(ana.client.call::<ChatList>(()).await.unwrap().is_empty());
    refused(ana.send(&thread.id, "Still there?").await, code::NOT_FOUND);
    assert_eq!(agent.turns().len(), 1);
}

#[tokio::test]
async fn removing_a_member_stops_their_turns_and_deletes_their_logins() {
    let repo = test_repo();
    let agent = Fake::new([vec![Step::UntilStopped], vec![Step::UntilStopped]]);
    let hub = chat_hub(no_programs(), agent.clone(), repo.path()).await;
    let ana = hub.member("Ana").await;
    let logins = hub.server.home.path().join("chat-logins");
    let homes = CredentialHomes::new(&logins, no_programs());
    for member in [&ana.member.id, &hub.owner.id] {
        homes
            .set_api_key(member, ChatProvider::Claude, "sk-test-0123456789")
            .await
            .unwrap();
    }
    let id = ana.member.id.clone();
    let ana = Talk::new(hub.signed_in(&ana.token).await);
    let mut olga = Talk::new(local(&hub.server).await);
    // One turn she started, one that uses her login.
    let (hers, olgas) = (ana.create().await.id, olga.create().await.id);
    olga.open(&olgas).await;
    ana.send(&olgas, "work").await.unwrap();
    olga.send(&hers, "work").await.unwrap();
    until("both turns", || async {
        (agent.turns().len() == 2).then_some(())
    })
    .await;
    hub.remove(&id).await;
    tokio::time::timeout(WAIT, ana.client.closed())
        .await
        .expect("her connection ends");
    assert_eq!(olga.ended(1).await.state, ChatTurnState::Stopped);
    olga.events.clear();
    olga.open(&hers).await;
    assert_eq!(olga.ended(1).await.state, ChatTurnState::Stopped);
    until("her logins to go", || async {
        let left = std::fs::read_dir(&logins).unwrap().count();
        (left == 1).then_some(())
    })
    .await;
    // Nobody can use her login after that.
    olga.send(&hers, "more").await.unwrap();
    let after = olga.ended(2).await;
    assert_eq!(after.error, Some(ChatTurnError::AccessRemoved));
}

/// Stand-ins for the CLIs that keep a login the way the real ones do.
#[cfg(unix)]
fn programs(dir: &Path) -> Programs {
    use std::os::unix::fs::PermissionsExt;
    let script = |name: &str, text: &str| -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{text}")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    };
    Programs {
        claude: script(
            "claude",
            r#"f="$CLAUDE_CONFIG_DIR/.credentials.json"
case "$1 $2" in
"auth status")
  if [ -f "$f" ]; then echo '{"loggedIn":true,"authMethod":"claude.ai"}'
  else echo '{"loggedIn":false}'; exit 1; fi ;;
"auth login")
  echo "Open https://sign-in.test and type the code"
  read code
  [ "$code" = good ] && echo '{}' > "$f" ;;
"auth logout") rm -f "$f" ;;
esac
"#,
        ),
        codex: script(
            "codex",
            r#"f="$CODEX_HOME/auth.json"
case "$1 $2" in
"login status")
  if [ -f "$f" ]; then echo "Logged in using an API key"
  else echo "Not logged in"; exit 1; fi ;;
"login --with-api-key") cat > "$f" ;;
logout*) rm -f "$f" ;;
esac
"#,
        ),
    }
}

#[cfg(unix)]
async fn login(client: &Client, provider: ChatProvider) -> ChatLogin {
    let all = client.call::<ChatLoginList>(()).await.unwrap();
    let one = all.into_iter().find(|l| l.provider == provider).unwrap();
    assert!(one.installed);
    one.login
}

#[cfg(unix)]
fn files_with(dir: &Path, text: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(files_with(&path, text));
        } else if String::from_utf8_lossy(&std::fs::read(&path).unwrap_or_default()).contains(text)
        {
            found.push(path);
        }
    }
    found
}

#[cfg(unix)]
#[tokio::test]
async fn an_api_key_is_stored_for_its_member_and_never_comes_back() {
    let bin = tempfile::tempdir().unwrap();
    let repo = test_repo();
    let hub = chat_hub(programs(bin.path()), Fake::new([]), repo.path()).await;
    let (ana, bea) = (hub.member("Ana").await, hub.member("Bea").await);
    let ana = Talk::new(hub.signed_in(&ana.token).await);
    let bea = Talk::new(hub.signed_in(&bea.token).await);
    let thread = ana.create().await.id;
    let key = "sk-test-0123456789abcdef";
    for provider in ["claude", "codex"] {
        let params = json!({"provider": provider, "key": key});
        let reply = ana.client.call_raw("chat.login.key", params).await.unwrap();
        assert_eq!(reply, Value::Null);
    }
    for provider in [ChatProvider::Claude, ChatProvider::Codex] {
        assert_eq!(login(&ana.client, provider).await, ChatLogin::ApiKey);
        assert_eq!(login(&bea.client, provider).await, ChatLogin::None);
    }
    // With a key, everyone may send.
    assert!(bea.open(&thread).await.can_send);
    // It is in Ana's own files, and in neither the database nor an error.
    let kept = files_with(hub.server.home.path(), key);
    let logins = hub.server.home.path().join("chat-logins");
    assert_eq!(kept.len(), 2, "{kept:?}");
    assert!(kept.iter().all(|path| path.starts_with(&logins)));
    let wrong = json!({"provider": key, "key": key});
    let error = ana.client.call_raw("chat.login.key", wrong).await;
    assert!(!format!("{:?}", error.unwrap_err()).contains(key));
    assert!(hub.audit().await.contains(&"chat.login.key".to_owned()));

    for provider in [ChatProvider::Claude, ChatProvider::Codex] {
        let params = ChatLoginClearParams { provider };
        ana.client.call::<ChatLoginClear>(params).await.unwrap();
        assert_eq!(login(&ana.client, provider).await, ChatLogin::None);
    }
    assert!(files_with(&logins, key).is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn signing_in_is_the_clis_own_flow_and_seen_by_that_member_only() {
    use base64::Engine;
    let base64 = base64::engine::general_purpose::STANDARD;
    let bin = tempfile::tempdir().unwrap();
    let repo = test_repo();
    let hub = chat_hub(programs(bin.path()), Fake::new([]), repo.path()).await;
    let (ana, bea) = (hub.member("Ana").await, hub.member("Bea").await);
    let mut ana = Talk::new(hub.signed_in(&ana.token).await);
    let mut bea = Talk::new(hub.signed_in(&bea.token).await);
    let thread = ana.create().await.id;
    let start = ChatLoginStartParams {
        provider: ChatProvider::Claude,
        cols: 80,
        rows: 24,
    };
    ana.client
        .call::<ChatLoginStart>(start.clone())
        .await
        .unwrap();
    refused(
        ana.client.call::<ChatLoginStart>(start.clone()).await,
        code::FAILED,
    );
    let mut shown = String::new();
    let mut typed = false;
    let done: ChatLoginDoneParams = loop {
        let note = tokio::time::timeout(WAIT, ana.notes.recv()).await;
        let note = note.expect("the sign-in goes on").unwrap();
        if note.method == ChatLoginDone::NAME {
            break serde_json::from_value(note.params).unwrap();
        }
        if note.method != ChatLoginOutput::NAME {
            continue;
        }
        let output: ChatLoginOutputParams = serde_json::from_value(note.params).unwrap();
        shown += &String::from_utf8_lossy(&base64.decode(output.data).unwrap());
        if !typed && shown.contains("type the code") {
            typed = true;
            let data = base64.encode("good\r");
            let input = ChatLoginInputParams { data };
            ana.client.call::<ChatLoginInput>(input).await.unwrap();
        }
    };
    assert!(shown.contains("https://sign-in.test"), "{shown}");
    assert_eq!(done.login, ChatLogin::Subscription);
    refused(ana.client.call::<ChatLoginStart>(start).await, code::FAILED);
    // The rule of 027: on a subscription only the thread's owner sends.
    assert!(!bea.open(&thread).await.can_send);
    refused(bea.send(&thread, "Hi").await, code::FAILED);
    ana.send(&thread, "Hi").await.unwrap();
    bea.ended(1).await;
    while let Ok(note) = bea.notes.try_recv() {
        assert!(!note.method.starts_with("chat.login"), "{}", note.method);
    }
    let params = ChatLoginClearParams {
        provider: ChatProvider::Claude,
    };
    ana.client.call::<ChatLoginClear>(params).await.unwrap();
    assert_eq!(
        login(&ana.client, ChatProvider::Claude).await,
        ChatLogin::None
    );
}

#[tokio::test]
async fn a_joined_machine_shows_the_hubs_chat_and_continues_after_a_lost_line() {
    let repo = test_repo();
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let agent = Fake::new([vec![says("one"), Step::Gate(gate.clone()), says("two")]]);
    let hub = chat_hub(no_programs(), agent, repo.path()).await;
    let invite = hub.invite().await;
    let (pc, client) = joined("pc", None, &invite.code, "Ana").await;
    let main = Talk::new(client);
    let ana = Talk::new(local(&pc).await);
    let thread = ana.create().await;
    assert_eq!(thread.owner.name, "Ana");
    assert_eq!(main.client.call::<ChatList>(()).await.unwrap().len(), 1);

    let mut ana = ana;
    assert_eq!(ana.open(&thread.id).await.you.name, "Ana");
    ana.send(&thread.id, "go").await.unwrap();
    ana.until("the first half", |events| {
        let messages = events
            .iter()
            .filter(|e| matches!(e.body, ChatEventBody::Message { .. }));
        (messages.count() == 2).then_some(())
    })
    .await;
    // The hub closes the member's connections, as when it restarts.
    hub.local
        .call::<MemberSetRole>(MemberRoleParams {
            member: thread.owner.id.clone(),
            role: Role::Admin,
        })
        .await
        .unwrap();
    tokio::time::timeout(WAIT, ana.client.closed())
        .await
        .expect("the thread's connection ends with its line to the hub");
    gate.add_permits(1);
    let mut again = Talk::new(local(&pc).await);
    again.events = ana.events;
    again.open(&thread.id).await;
    again.ended(1).await;
    assert_eq!(again.said(), ["Ana: go", "one", "two"]);
    again.no_holes();

    // A connection with no thread open stays, and dials again.
    assert!(!main.client.is_closed());
    assert_eq!(main.client.call::<ChatList>(()).await.unwrap().len(), 1);

    // After leaving, the hub's chat is gone.
    main.client.call::<HubLeave>(()).await.unwrap();
    tokio::time::timeout(WAIT, again.client.closed())
        .await
        .expect("leaving closes the line");
    refused(
        main.client.call::<ChatList>(()).await,
        code::METHOD_NOT_FOUND,
    );
}

/// An agent that calls one `rig` tool a turn, from its prompt
/// (`[Ana] build {...}`), and says what came back.
struct ToolUser {
    turns: std::sync::Mutex<Vec<Turn>>,
}

impl ToolUser {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            turns: Default::default(),
        })
    }

    fn token(&self) -> String {
        env(self.turns.lock().unwrap().last().unwrap())[MCP_TOKEN_ENV].clone()
    }
}

fn env(turn: &Turn) -> HashMap<String, String> {
    let tools = turn.tools.as_ref().expect("the agent gets tools");
    tools.env.iter().cloned().collect()
}

impl Provider for ToolUser {
    fn run(&self, turn: Turn, mut io: TurnIo) -> BoxFuture<'static, End> {
        self.turns.lock().unwrap().push(turn.clone());
        Box::pin(async move {
            let env = env(&turn);
            let server = rig_mcp::RigMcp::new(&env[MCP_URL_ENV], &env[MCP_TOKEN_ENV], turn.cwd)
                .keeping_runs();
            let (server_io, client_io) = tokio::io::duplex(1 << 20);
            tokio::spawn(rig_mcp::serve(server, server_io));
            let agent = ().serve(client_io).await.unwrap();
            let prompt = turn.prompt.split_once("] ").unwrap().1;
            let (tool, args) = prompt.split_once(' ').unwrap();
            let args: Value = serde_json::from_str(args).unwrap();
            let params = CallToolRequestParams::new(tool.to_owned())
                .with_arguments(args.as_object().unwrap().clone());
            let work = agent.call_tool(params);
            let result = tokio::select! {
                result = work => result.unwrap(),
                () = io.stopped() => return End::Stopped,
            };
            let text: Vec<String> = result
                .content
                .iter()
                .filter_map(|c| c.as_text().map(|t| t.text.clone()))
                .collect();
            let text = text.join("\n");
            io.send(Update::Message {
                id: "m".into(),
                text,
            })
            .await;
            End::Completed
        })
    }
}

#[tokio::test]
async fn an_agent_builds_on_a_joined_machine_with_the_access_of_whose_turn_it_is() {
    let repo = app_repo();
    git(repo.path(), &["add", "."]);
    git(repo.path(), &["commit", "-q", "-m", "app"]);
    let agent = ToolUser::new();
    let hub = chat_hub(no_programs(), agent.clone(), repo.path()).await;
    // Olga's Mac, private to her. She uses the chat from it.
    let (mac_server, mac) = joined("mac", replay(Duration::ZERO), &hub.first.code, "ignored").await;
    let mut olga = Talk::new(local(&mac_server).await);
    let bea = hub.member("Bea").await;
    let bea = Talk::new(hub.signed_in(&bea.token).await);
    sees(&hub.local, "mac").await;
    let thread = olga.create().await.id;
    olga.open(&thread).await;
    let build = r#"build {"path":"ios","node":"mac"}"#;

    // Bea's turn does not get at it, though the thread is Olga's.
    bea.send(&thread, build).await.unwrap();
    olga.ended(1).await;
    let said = olga.said();
    assert!(!said.last().unwrap().contains("Build failed"), "{said:?}");
    assert!(mac.call::<JobList>(()).await.unwrap().is_empty());

    // Olga's does, once she herself says so.
    olga.send(&thread, build).await.unwrap();
    let asked = olga.asked().await;
    assert_eq!(asked.title, "Use mac");
    assert_eq!(asked.only.as_ref().unwrap().name, "Olga");
    refused(bea.approve(&thread, &asked.id, true).await, code::FORBIDDEN);
    let token = agent.token();
    olga.approve(&thread, &asked.id, true).await.unwrap();
    olga.ended(2).await;
    let said = olga.said().pop().unwrap();
    assert!(said.contains("Build failed"), "{said}");
    assert!(said.contains("View.swift:12:5"), "{said}");
    assert!(!said.contains(&token));
    let jobs = hub.local.call::<JobList>(()).await.unwrap();
    let started_by = jobs[0].started_by.as_ref().unwrap();
    assert_eq!((jobs.len(), &*started_by.name), (1, "Olga"));
    assert!(hub.audit().await.contains(&"chat.machine".to_owned()));

    // The token ended with the turn.
    assert!(Client::connect(&hub.server.url, &token).await.is_err());

    // It asks again in the next one, and takes a no.
    olga.events.clear();
    olga.send(&thread, &format!("{build} ")).await.unwrap();
    let asked = olga.asked().await;
    bea.approve(&thread, &asked.id, false).await.unwrap();
    olga.ended(1).await;
    let said = olga.said().pop().unwrap();
    assert!(said.contains("was denied"), "{said}");
}

#[tokio::test]
async fn an_agents_token_opens_its_tools_and_nothing_else() {
    let (repo, other) = (test_repo(), test_repo());
    let agent = Fake::new([vec![Step::UntilStopped]]);
    let hub = chat_hub(no_programs(), agent.clone(), repo.path()).await;
    hub.open(other.path()).await;
    let ana = hub.member("Ana").await;
    let id = ana.member.id.clone();
    let ana = Talk::new(hub.signed_in(&ana.token).await);
    let thread = ana.create().await;
    ana.open(&thread.id).await;
    ana.send(&thread.id, "work").await.unwrap();
    until("the turn", || async {
        (agent.turns().len() == 1).then_some(())
    })
    .await;
    let env = env(&agent.turns()[0]);
    let token = &env[MCP_TOKEN_ENV];
    // On the loopback listener only.
    refused(auth(&mut hub.page().await, token).await, code::UNAUTHORIZED);
    let tools = Client::connect(&env[MCP_URL_ENV], token).await.unwrap();
    assert!(tools.call::<JobList>(()).await.unwrap().is_empty());
    for method in [
        "agent.spawn",
        "agent.list",
        "codex.start",
        "project.open",
        "member.list",
        "invite.create",
        "node.list",
        "chat.list",
        "chat.approve",
        "chat.login.list",
        "machine.share",
    ] {
        refused(
            tools.call_raw(method, json!({})).await,
            code::METHOD_NOT_FOUND,
        );
    }
    let project = repo.path().to_string_lossy().into_owned();
    let up = format!("{}/..", thread.worktree);
    for path in [other.path().to_string_lossy().into_owned(), project, up] {
        refused(
            tools.call_raw("project.audit", json!({"path": path})).await,
            code::FORBIDDEN,
        );
    }
    hub.remove(&id).await;
    tokio::time::timeout(WAIT, tools.closed())
        .await
        .expect("the agent's connection ends with its member's access");
}
