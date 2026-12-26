//! The Codex and Claude Code providers against stand-ins for the CLIs that
//! print what the real ones printed (Codex 0.157.1, Claude Code 2.1.358).
//! real_cli.rs runs the real ones.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rig_chat::Home;
use rig_chat::provider::{ClaudeCode, Codex, End, Provider, Turn, TurnIo, Update};
use rig_proto::chat::{ChatToolStatus, ChatTurnError};
use serde_json::Value;
use tokio::sync::{mpsc, watch};

struct Cli {
    dir: tempfile::TempDir,
}

impl Cli {
    /// `script` runs in the worktree; `say` prints a line, `hear NAME` keeps
    /// one line of input in the file NAME.
    fn new(script: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let text = format!(
            "#!/bin/sh\nsay() {{ printf '%s\\n' \"$1\"; }}\n\
             hear() {{ IFS= read -r line; printf '%s\\n' \"$line\" > \"$1\"; }}\n\
             printf '%s\\n' \"$@\" > args\nenv > env\n{script}\n"
        );
        // Copied by another process: a fork of a test running beside this one
        // could still hold a file open for writing that we wrote ourselves,
        // and Linux does not run such a file.
        let path = dir.path().join("cli.new");
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        let copy = std::process::Command::new("cp")
            .arg("-p")
            .arg(&path)
            .arg(dir.path().join("cli"))
            .status();
        assert!(copy.unwrap().success());
        Self { dir }
    }

    fn program(&self) -> PathBuf {
        self.dir.path().join("cli")
    }

    fn file(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.path().join(name)).unwrap()
    }

    fn json(&self, name: &str) -> Value {
        serde_json::from_str(&self.file(name)).unwrap()
    }

    fn turn(&self, session: Option<&str>) -> Turn {
        Turn {
            cwd: self.dir.path().to_owned(),
            prompt: "[Ann] make a file".into(),
            model: Some("some-model".into()),
            session: session.map(str::to_owned),
            home: Home {
                env: vec![("MEMBER_HOME".into(), "ann".into())],
                ..Home::default()
            },
            tools: None,
        }
    }
}

/// Runs a turn, answering every question with `allow`; `None` stops the turn
/// at the first question. Gives the updates as short lines.
async fn run(provider: &dyn Provider, turn: Turn, allow: Option<bool>) -> (End, Vec<String>) {
    let (updates, mut inbox) = mpsc::channel(16);
    let (stop, stopped) = watch::channel(false);
    let io = TurnIo {
        updates,
        stop: stopped,
    };
    let task = tokio::spawn(provider.run(turn, io));
    let mut seen = Vec::new();
    let mut held = Vec::new();
    while let Some(update) = tokio::time::timeout(Duration::from_secs(20), inbox.recv())
        .await
        .expect("the provider hangs")
    {
        seen.push(match update {
            Update::Session(id) => format!("session {id}"),
            Update::Text { id, text } => format!("text {id} {text}"),
            Update::Message { id, text } => format!("message {id} {text}"),
            Update::Tool(tool) => format!(
                "tool {} {} {} {}",
                tool.id,
                tool.title,
                match tool.status {
                    ChatToolStatus::Running => "running",
                    ChatToolStatus::Done => "done",
                    ChatToolStatus::Failed => "failed",
                },
                tool.output.unwrap_or_default()
            ),
            Update::Ask { ask, answer, .. } => {
                match allow {
                    Some(allow) => answer.send(allow).unwrap(),
                    None => {
                        held.push(answer);
                        stop.send_replace(true);
                    }
                }
                format!("ask {}: {}", ask.title, ask.detail)
            }
            Update::Withdrawn { .. } => "withdrawn".into(),
        });
    }
    (task.await.unwrap(), seen)
}

const CLAUDE: &str = r#"
hear init; hear prompt
say 'a warning that is not JSON'
say '{"type":"system","subtype":"init","session_id":"s-1","permissionMode":"default"}'
say '{"type":"stream_event","event":{"type":"message_start","message":{"id":"msg_1"}},"parent_tool_use_id":null}'
say '{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}},"parent_tool_use_id":null}'
say '{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"I will"}},"parent_tool_use_id":null}'
say '{"type":"assistant","message":{"id":"msg_1","content":[{"type":"text","text":"I will run it."}]},"parent_tool_use_id":null}'
say '{"type":"stream_event","event":{"type":"content_block_start","index":1,"content_block":{"type":"tool_use"}},"parent_tool_use_id":null}'
say '{"type":"assistant","message":{"id":"msg_1","content":[{"type":"tool_use","id":"toolu_1","name":"Bash","input":{"command":"touch made.txt","description":"Make a file"}}]},"parent_tool_use_id":null}'
say '{"type":"control_request","request_id":"r-1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"touch made.txt","description":"Make a file"},"tool_use_id":"toolu_1"}}'
hear answer
"#;

#[tokio::test]
async fn claude_asks_through_us_and_goes_on_with_the_answer() {
    for allow in [true, false] {
        let cli = Cli::new(&format!(
            "{CLAUDE}{}",
            r#"
say '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_1","content":"hi","is_error":false}]},"parent_tool_use_id":null}'
say '{"type":"result","subtype":"success","is_error":false,"session_id":"s-1"}'
cat > /dev/null
"#
        ));
        let provider = ClaudeCode::new(cli.program());
        let (end, seen) = run(&provider, cli.turn(None), Some(allow)).await;
        assert_eq!(end, End::Completed);
        assert_eq!(
            seen,
            [
                "session s-1",
                "text msg_1:0 I will",
                "message msg_1:0 I will run it.",
                "tool toolu_1 touch made.txt running ",
                "ask Bash: touch made.txt",
                "tool toolu_1 touch made.txt done hi",
            ]
        );
        let answer = &cli.json("answer")["response"];
        assert_eq!(answer["request_id"], "r-1");
        let expected = if allow { "allow" } else { "deny" };
        assert_eq!(answer["response"]["behavior"], expected);
        if allow {
            assert_eq!(
                answer["response"]["updatedInput"]["command"],
                "touch made.txt"
            );
        }
        let prompt = cli.json("prompt");
        assert_eq!(prompt["message"]["content"][0]["text"], "[Ann] make a file");
        let args = cli.file("args");
        for pair in [
            "--permission-prompt-tool\nstdio\n",
            "--permission-mode\ndefault\n",
            "--model\nsome-model\n",
        ] {
            assert!(args.contains(pair), "{pair}");
        }
        assert!(!args.contains("--resume"));
        assert!(cli.file("env").contains("MEMBER_HOME=ann"));
    }
}

#[tokio::test]
async fn claude_is_interrupted_and_continues_its_session_later() {
    let cli = Cli::new(&format!(
        "{CLAUDE}{}",
        r#"
say '{"type":"control_cancel_request","request_id":"r-1"}'
say '{"type":"result","subtype":"error_during_execution","is_error":true}'
cat > /dev/null
exit 1
"#
    ));
    let provider = ClaudeCode::new(cli.program());
    let (end, seen) = run(&provider, cli.turn(Some("s-1")), None).await;
    assert_eq!(end, End::Stopped);
    assert_eq!(seen.last().unwrap(), "withdrawn");
    assert_eq!(cli.json("answer")["request"]["subtype"], "interrupt");
    assert!(cli.file("args").contains("--resume\ns-1\n"));
}

const CODEX: &str = r#"
hear init; say '{"id":"initialize","result":{}}'
hear initialized
hear account; say '{"method":"remoteControl/status/changed","params":{}}'
say '{"id":"account/read","result":{"account":{"type":"apiKey"},"requiresOpenaiAuth":true}}'
hear thread
"#;
const CODEX_TURN: &str = r#"
hear turn; say '{"id":"turn-start","result":{"turn":{"id":"u-1","status":"inProgress"}}}'
say '{"method":"turn/started","params":{"threadId":"t-1","turn":{"id":"u-1"}}}'
say '{"method":"item/started","params":{"threadId":"t-1","turnId":"u-1","item":{"type":"commandExecution","id":"c1","command":"/bin/bash -lc \"touch made.txt\"","status":"inProgress","commandActions":[{"type":"unknown","command":"touch made.txt"}],"aggregatedOutput":null}}}'
say '{"method":"item/commandExecution/requestApproval","id":0,"params":{"kind":"command","threadId":"t-1","turnId":"u-1","itemId":"c1","reason":"Need it","command":"/bin/bash -lc \"touch made.txt\""}}'
hear answer
"#;

#[tokio::test]
async fn codex_asks_through_us_and_goes_on_with_the_answer() {
    for (allow, decision) in [(true, "accept"), (false, "decline")] {
        let cli = Cli::new(&format!(
            "{CODEX}{}{CODEX_TURN}{}",
            r#"say '{"id":"thread/start","result":{"thread":{"id":"t-1"}}}'"#,
            r#"
say '{"method":"serverRequest/resolved","params":{"threadId":"t-1","requestId":0}}'
say '{"method":"item/completed","params":{"threadId":"t-1","turnId":"u-1","item":{"type":"commandExecution","id":"c1","command":"x","status":"completed","commandActions":[{"command":"touch made.txt"}],"aggregatedOutput":"ok"}}}'
say '{"method":"item/agentMessage/delta","params":{"threadId":"t-1","turnId":"u-1","itemId":"m1","delta":"All "}}'
say '{"method":"item/completed","params":{"threadId":"t-1","turnId":"u-1","item":{"type":"agentMessage","id":"m1","text":"All done."}}}'
say '{"method":"turn/completed","params":{"threadId":"t-1","turn":{"id":"u-1","status":"completed"}}}'
cat > /dev/null
"#
        ));
        let provider = Codex::new(cli.program());
        let (end, seen) = run(&provider, cli.turn(None), Some(allow)).await;
        assert_eq!(end, End::Completed);
        assert_eq!(
            seen,
            [
                "session t-1",
                "tool c1 touch made.txt running ",
                "ask Run a command: /bin/bash -lc \"touch made.txt\"",
                "withdrawn",
                "tool c1 touch made.txt done ok",
                "text m1 All ",
                "message m1 All done.",
            ]
        );
        assert_eq!(
            cli.json("answer"),
            serde_json::json!({"id":0,"result":{"decision":decision}})
        );
        let thread = &cli.json("thread")["params"];
        assert_eq!(thread["approvalPolicy"], "on-request");
        assert_eq!(thread["sandbox"], "workspace-write");
        assert_eq!(thread["model"], "some-model");
        assert_eq!(Path::new(thread["cwd"].as_str().unwrap()), cli.dir.path());
    }
}

#[tokio::test]
async fn codex_is_interrupted_and_continues_its_thread_later() {
    let cli = Cli::new(&format!(
        "{CODEX}{}{CODEX_TURN}{}",
        r#"say '{"id":"thread/resume","result":{"thread":{"id":"t-1"}}}'"#,
        r#"
say '{"method":"turn/completed","params":{"threadId":"t-1","turn":{"id":"u-1","status":"interrupted"}}}'
cat > /dev/null
"#
    ));
    let provider = Codex::new(cli.program());
    let (end, _) = run(&provider, cli.turn(Some("t-1")), None).await;
    assert_eq!(end, End::Stopped);
    let answer = cli.json("answer");
    assert_eq!(answer["method"], "turn/interrupt");
    assert_eq!(answer["params"]["turnId"], "u-1");
    assert_eq!(cli.json("thread")["params"]["threadId"], "t-1");
}

#[tokio::test]
async fn failures_are_told_apart() {
    let gone = PathBuf::from("/nowhere/cli");
    let cli = Cli::new("exit 3");
    let failed = |error| End::Failed(error);
    for (provider, end) in [
        (
            Box::new(Codex::new(&gone)) as Box<dyn Provider>,
            failed(ChatTurnError::NotInstalled),
        ),
        (
            Box::new(ClaudeCode::new(&gone)),
            failed(ChatTurnError::NotInstalled),
        ),
        (
            Box::new(Codex::new(cli.program())),
            failed(ChatTurnError::Provider),
        ),
        (
            Box::new(ClaudeCode::new(cli.program())),
            failed(ChatTurnError::Provider),
        ),
    ] {
        assert_eq!(run(&*provider, cli.turn(None), None).await.0, end);
    }
    let signed_out = Cli::new(
        r#"
hear init; say '{"id":"initialize","result":{}}'
hear initialized
hear account; say '{"id":"account/read","result":{"account":null,"requiresOpenaiAuth":true}}'
cat > /dev/null"#,
    );
    assert_eq!(
        run(
            &Codex::new(signed_out.program()),
            signed_out.turn(None),
            None
        )
        .await,
        (failed(ChatTurnError::NotSignedIn), vec![])
    );
    let lost = Cli::new(&format!(
        "{CODEX}say '{}'\ncat > /dev/null",
        r#"{"id":"thread/resume","error":{"code":-32600,"message":"no rollout found"}}"#
    ));
    assert_eq!(
        run(&Codex::new(lost.program()), lost.turn(Some("t")), None).await,
        (failed(ChatTurnError::SessionLost), vec![])
    );
}

#[tokio::test]
async fn dropping_a_turn_kills_what_the_agent_started() {
    let cli = Cli::new("sleep 300 &\nprintf '%s' \"$!\" > pid.new; mv pid.new pid\nwait");
    let (updates, _inbox) = mpsc::channel(16);
    let (_stop, stop) = watch::channel(false);
    let turn = cli.turn(None);
    let task = tokio::spawn(ClaudeCode::new(cli.program()).run(turn, TurnIo { updates, stop }));
    let pid = cli.dir.path().join("pid");
    let wait_for = async |done: &dyn Fn() -> bool| {
        for _ in 0..200 {
            if done() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("it did not happen");
    };
    wait_for(&|| pid.exists()).await;
    let child: i32 = cli.file("pid").parse().unwrap();
    task.abort();
    let child = rustix::process::Pid::from_raw(child).unwrap();
    // A killed process nobody waited for still answers a signal; init
    // collects it, except in a container without one.
    let dead = || {
        rustix::process::test_kill_process(child).is_err()
            || std::fs::read_to_string(format!("/proc/{}/stat", child.as_raw_nonzero()))
                .is_ok_and(|stat| stat.contains(") Z "))
    };
    wait_for(&dead).await;
}
