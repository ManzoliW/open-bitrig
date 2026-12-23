//! Asks the helper in a running app (see [`crate::helper`]) for its
//! accessibility elements and to act on them: one JSON line to its server
//! on 127.0.0.1 and one back, with the run's token. Plain TCP, so it builds
//! and is tested on every OS; only a Mac node has apps to talk to.

use std::time::Duration;

use rig_proto::methods::{UiAction, UiTree};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

use crate::AppleError;
use crate::helper::{CONTROL, control_token, run_dir};

const TOOL: &str = "the app's rig helper";

/// How long the app may take to answer: its main thread does the work, and
/// may be busy. Tests wait longer: a CI runner's simulator can be very slow.
const ANSWER: Duration = Duration::from_secs(if cfg!(test) { 60 } else { 15 });

fn not_running(udid: &str) -> AppleError {
    AppleError::Choice(format!(
        "no app started by rig is running on simulator {udid}: start it with `rig run` (a Debug \
         build); UI control needs rig's helper in the app (node.ui_control, on by default)"
    ))
}

fn helper_error(message: impl Into<String>) -> AppleError {
    AppleError::Tool {
        tool: TOOL,
        message: message.into(),
    }
}

/// The port the app on `udid` listens on, once its helper has started.
fn port(udid: &str) -> Result<u16, AppleError> {
    let text = std::fs::read_to_string(run_dir(udid).join(CONTROL)).map_err(|_| {
        AppleError::Choice(format!(
            "the app on simulator {udid} has not started UI control (yet): it may still be \
             launching, or its helper did not load (see the run's log)"
        ))
    })?;
    let info: Value = serde_json::from_str(&text).map_err(|e| AppleError::Parse {
        tool: TOOL,
        message: e.to_string(),
    })?;
    info["port"]
        .as_u64()
        .and_then(|p| u16::try_from(p).ok())
        .ok_or_else(|| AppleError::Parse {
            tool: TOOL,
            message: format!("no port in {text}"),
        })
}

/// One request to the app on `udid`: `snapshot`, or an action.
async fn request(udid: &str, action: Option<&UiAction>) -> Result<Value, AppleError> {
    let token = control_token(udid).ok_or_else(|| not_running(udid))?;
    let port = port(udid)?;
    let mut body = match action {
        Some(action) => serde_json::to_value(action).map_err(|e| helper_error(e.to_string()))?,
        None => json!({"action": "snapshot"}),
    };
    body["token"] = Value::String(token);
    let mut line = body.to_string();
    line.push('\n');

    let talk = async {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.map_err(|e| {
            helper_error(format!(
                "cannot reach it on port {port} ({e}); the app may have quit"
            ))
        })?;
        stream.write_all(line.as_bytes()).await?;
        let mut reply = String::new();
        BufReader::new(stream).read_line(&mut reply).await?;
        Ok::<_, AppleError>(reply)
    };
    let reply = tokio::time::timeout(ANSWER, talk)
        .await
        .map_err(|_| AppleError::Timeout {
            tool: "the app's rig helper",
            after_s: ANSWER.as_secs(),
            udid: Some(udid.to_owned()),
        })??;
    let reply: Value = serde_json::from_str(reply.trim()).map_err(|e| AppleError::Parse {
        tool: TOOL,
        message: format!("{e}: {reply:?}"),
    })?;
    if reply["ok"].as_bool() == Some(true) {
        Ok(reply["result"].clone())
    } else {
        Err(AppleError::Choice(
            reply["error"]
                .as_str()
                .unwrap_or("the app said no")
                .to_owned(),
        ))
    }
}

/// The app's accessibility elements on simulator `udid`.
pub async fn snapshot(udid: &str) -> Result<UiTree, AppleError> {
    let result = request(udid, None).await?;
    serde_json::from_value(result).map_err(|e| AppleError::Parse {
        tool: TOOL,
        message: e.to_string(),
    })
}

/// Does `action` in the app on simulator `udid`; says what was done.
pub async fn act(udid: &str, action: &UiAction) -> Result<String, AppleError> {
    let result = request(udid, Some(action)).await?;
    Ok(result.as_str().unwrap_or("done").to_owned())
}

#[cfg(test)]
mod tests {
    use rig_proto::methods::UiTarget;
    use tokio::net::TcpListener;

    use super::*;
    use crate::helper::{Features, RunDir};

    /// A helper's server that answers each request with `answer(request)`.
    async fn fake_app(udid: &str, answer: fn(Value) -> Value) -> RunDir {
        let run = RunDir::new(
            udid,
            Features {
                frames: false,
                control: true,
            },
        )
        .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        std::fs::write(run.dir().join(CONTROL), format!("{{\"port\":{port}}}")).unwrap();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (read, mut write) = stream.into_split();
                let mut line = String::new();
                BufReader::new(read).read_line(&mut line).await.unwrap();
                let mut reply = answer(serde_json::from_str(&line).unwrap()).to_string();
                reply.push('\n');
                write.write_all(reply.as_bytes()).await.unwrap();
            }
        });
        run
    }

    #[tokio::test]
    async fn asks_the_app_with_the_runs_token() {
        let udid = format!("TEST-{}-UI", std::process::id());
        let run = fake_app(&udid, |request| {
            let token = request["token"].as_str().unwrap_or_default();
            if token.len() != 48 {
                return json!({"ok": false, "error": "wrong token"});
            }
            match request["action"].as_str() {
                Some("snapshot") => json!({"ok": true, "result": {
                    "app": "dev.rig.HelloRig",
                    "screen": {"width": 390, "height": 844, "scale": 3},
                    "elements": [{"ref": "e1", "role": "button", "label": "Tapped 0 times",
                        "value": "", "id": "", "frame": {"x": 1, "y": 2, "width": 3, "height": 4},
                        "enabled": true, "selected": false, "focused": false}]
                }}),
                Some("tap") if request["target"]["ref"] == "e1" => {
                    json!({"ok": true, "result": "tapped button \"Tapped 0 times\""})
                }
                _ => json!({"ok": false, "error": "e9 is gone; take a new snapshot"}),
            }
        })
        .await;

        let tree = snapshot(&udid).await.unwrap();
        assert_eq!(tree.app, "dev.rig.HelloRig");
        assert_eq!(tree.elements[0].label, "Tapped 0 times");
        assert_eq!(tree.screen.scale, 3.0);

        let tap = |r: &str| UiAction::Tap {
            target: UiTarget::by_ref(r),
        };
        assert_eq!(
            act(&udid, &tap("e1")).await.unwrap(),
            "tapped button \"Tapped 0 times\""
        );
        let gone = act(&udid, &tap("e9")).await.unwrap_err().to_string();
        assert_eq!(gone, "e9 is gone; take a new snapshot");

        drop(run);
        let ended = snapshot(&udid).await.unwrap_err().to_string();
        assert!(ended.contains("no app started by rig"), "{ended}");
        let _ = std::fs::remove_dir_all(run_dir(&udid));
    }

    #[tokio::test]
    async fn an_app_still_launching_says_so() {
        let udid = format!("TEST-{}-LAUNCHING", std::process::id());
        let run = RunDir::new(
            &udid,
            Features {
                frames: false,
                control: true,
            },
        )
        .unwrap();
        let early = snapshot(&udid).await.unwrap_err().to_string();
        assert!(early.contains("has not started UI control"), "{early}");
        drop(run);
        let _ = std::fs::remove_dir_all(run_dir(&udid));
    }
}
