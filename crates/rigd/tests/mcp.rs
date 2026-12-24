//! M7 on any OS: an MCP client (the coding agent's side) drives `rig mcp`
//! against a PC rigd paired with a node whose Xcode is a replayed
//! recording. Builds report the planted error as path:line:col, runs come
//! back once the app is running, and screenshots are images.

mod common;

use std::path::{Path, PathBuf};
use std::time::Duration;

use common::{Server, start_with, test_repo};
use rig_android::Android;
use rig_apple::Xcode;
use rig_core::client::Client;
use rig_core::config::NodeConfig;
use rig_mcp::RigMcp;
use rig_proto::methods::{
    JobList, JobStatus, NodeAdd, NodeAddParams, NodeLink, NodeList, PairStart, SimParams,
    SimSnapshot,
};
use rmcp::ServiceExt;
use rmcp::model::{CallToolRequestParams, CallToolResult};
use rmcp::service::{RoleClient, RunningService};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../rig-apple/fixtures")
        .join(name)
}

/// A PC paired with a node replaying `fixture`.
async fn paired(fixture: PathBuf) -> (Server, Server) {
    paired_with(fixture, None).await
}

/// The same, with `android` as the PC's SDK.
async fn paired_with(fixture: PathBuf, android: Option<Android>) -> (Server, Server) {
    let config = NodeConfig {
        bind: "127.0.0.1".into(),
        port: 0,
        discovery: false,
        cpu_preview: false,
        ui_control: true,
    };
    let xcode = Some(Xcode::replay(fixture, Duration::from_millis(5)));
    let mac_server = start_with(move |s| {
        s.with_name("mac")
            .with_node_config(config)
            .with_xcode(xcode)
    })
    .await;
    let pc_server = start_with(|s| s.with_name("pc").with_xcode(None).with_android(android)).await;
    let mac = Client::connect(&mac_server.url, &mac_server.token)
        .await
        .unwrap();
    let pc = Client::connect(&pc_server.url, &pc_server.token)
        .await
        .unwrap();
    let code = mac.call::<PairStart>(()).await.unwrap();
    pc.call::<NodeAdd>(NodeAddParams {
        host: "127.0.0.1".into(),
        code: code.code.clone(),
        port: Some(code.port),
    })
    .await
    .unwrap();
    for _ in 0..100 {
        let list = pc.call::<NodeList>(()).await.unwrap();
        if matches!(
            list.paired.first().map(|n| &n.link),
            Some(NodeLink::Connected { .. })
        ) {
            return (mac_server, pc_server);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the node link did not come up");
}

/// The agent's side: an MCP client talking to `rig mcp` started in `cwd`.
async fn agent(pc: &Server, cwd: &Path) -> RunningService<RoleClient, ()> {
    let (server_io, client_io) = tokio::io::duplex(1 << 20);
    let server = RigMcp::new(pc.url.clone(), pc.token.clone(), cwd.to_path_buf());
    tokio::spawn(rig_mcp::serve(server, server_io));
    ().serve(client_io).await.unwrap()
}

async fn call(
    agent: &RunningService<RoleClient, ()>,
    tool: &str,
    args: serde_json::Value,
) -> CallToolResult {
    let mut params = CallToolRequestParams::new(tool.to_owned());
    if let serde_json::Value::Object(args) = args {
        params = params.with_arguments(args);
    }
    tokio::time::timeout(Duration::from_secs(60), agent.call_tool(params))
        .await
        .expect("the tool answers")
        .unwrap()
}

fn text(result: &CallToolResult) -> String {
    result
        .content
        .iter()
        .filter_map(|c| c.as_text().map(|t| t.text.clone()))
        .collect::<Vec<_>>()
        .join("\n")
}

fn app_repo() -> tempfile::TempDir {
    let repo = test_repo();
    let ios = repo.path().join("ios");
    std::fs::create_dir_all(ios.join("App.xcodeproj")).unwrap();
    std::fs::write(ios.join("App.xcodeproj/project.pbxproj"), "// project\n").unwrap();
    std::fs::create_dir_all(ios.join("Sources/App")).unwrap();
    std::fs::write(ios.join("Sources/App/View.swift"), "struct View {}\n").unwrap();
    std::fs::write(ios.join("Sources/App/Model.swift"), "struct Model {}\n").unwrap();
    repo
}

#[tokio::test]
async fn tools_are_listed_with_instructions() {
    let (_mac, pc) = paired(fixture("replay-run")).await;
    let repo = app_repo();
    let agent = agent(&pc, repo.path()).await;
    let info = agent.peer_info().expect("server info");
    assert_eq!(
        info.server_info.as_ref().map(|i| i.name.as_str()),
        Some("rig")
    );
    assert!(
        info.instructions
            .as_deref()
            .unwrap_or("")
            .contains("`build`")
    );
    let mut names: Vec<String> = agent
        .list_all_tools()
        .await
        .unwrap()
        .into_iter()
        .map(|t| t.name.to_string())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "audit",
            "build",
            "fill",
            "logs",
            "run",
            "screenshot",
            "scroll",
            "simulators",
            "snapshot",
            "stop",
            "tap",
            "type",
            "wait"
        ]
    );
    let sims = call(&agent, "simulators", serde_json::json!({})).await;
    assert!(text(&sims).contains("iPhone 17 Pro"), "{}", text(&sims));
    agent.cancel().await.unwrap();
}

#[tokio::test]
async fn a_build_reports_the_planted_error_where_the_agent_can_open_it() {
    let (_mac, pc) = paired(fixture("replay-app")).await;
    let repo = app_repo();
    let agent = agent(&pc, repo.path()).await;
    // Relative to the agent's working folder, the way agents pass paths.
    let result = call(&agent, "build", serde_json::json!({ "path": "ios" })).await;
    let out = text(&result);
    assert_ne!(result.is_error, Some(true), "{out}");
    assert!(out.contains("Build failed"), "{out}");
    let at = Path::new("ios")
        .join("Sources")
        .join("App")
        .join("View.swift");
    assert!(
        out.contains(&format!(
            "{}:12:5: error: Cannot find 'titel' in scope",
            at.display()
        )),
        "{out}"
    );

    // `logs` with no job: the newest, which is this build.
    let logs = text(&call(&agent, "logs", serde_json::json!({ "lines": 40 })).await);
    assert!(logs.contains("failed."), "{logs}");
    assert!(logs.contains("** BUILD FAILED **"), "{logs}");
    agent.cancel().await.unwrap();
}

#[tokio::test]
async fn audit_needs_no_mac_and_names_places_and_fixes() {
    let pc = start_with(|s| s.with_name("pc").with_xcode(None)).await;
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let agent = agent(&pc, &examples).await;
    let result = call(&agent, "audit", serde_json::json!({ "path": "HelloRig" })).await;
    let out = text(&result);
    assert_ne!(result.is_error, Some(true), "{out}");
    assert!(
        out.starts_with("Audited HelloRig (iOS): 1 error, 1 warning."),
        "{out}"
    );
    let at = Path::new("HelloRig")
        .join("HelloRig.xcodeproj")
        .join("project.pbxproj");
    assert!(
        out.contains(&format!(
            "{}: error: the app has no app icon [ios.icon]\n  fix: ",
            at.display()
        )),
        "{out}"
    );

    let none = call(&agent, "audit", serde_json::json!({ "path": "nope" })).await;
    assert_eq!(none.is_error, Some(true));
    assert!(text(&none).contains("is not a folder"), "{}", text(&none));
    agent.cancel().await.unwrap();
}

#[tokio::test]
async fn run_returns_once_the_app_is_running_then_screenshot_and_stop() {
    let (_mac, pc) = paired(fixture("replay-run")).await;
    let repo = app_repo();
    let agent = agent(&pc, &repo.path().join("ios")).await;

    // Nothing has run yet, and the recording has no booted simulator.
    let none = call(&agent, "screenshot", serde_json::json!({})).await;
    assert_eq!(none.is_error, Some(true));
    assert!(
        text(&none).contains("no simulator is running"),
        "{}",
        text(&none)
    );

    let run = call(
        &agent,
        "run",
        serde_json::json!({ "simulator": "iPhone 17" }),
    )
    .await;
    let out = text(&run);
    assert_ne!(run.is_error, Some(true), "{out}");
    assert!(out.contains("is running on iPhone 17"), "{out}");
    assert!(out.contains("App started"), "{out}");

    let shot = call(&agent, "screenshot", serde_json::json!({})).await;
    assert_ne!(shot.is_error, Some(true), "{}", text(&shot));
    let image = shot
        .content
        .iter()
        .find_map(|c| c.as_image())
        .expect("an image");
    assert_eq!(image.mime_type, "image/png");
    assert!(image.data.starts_with("iVBORw0KGgo"), "a PNG, base64");

    // The app's screen as elements, and a tap that reports the screen after.
    let snapshot = text(&call(&agent, "snapshot", serde_json::json!({})).await);
    assert!(
        snapshot.contains("iPhone 17 (com.example.App):"),
        "{snapshot}"
    );
    assert!(
        snapshot.contains("button \"Tapped 0 times\" [ref=e2]"),
        "{snapshot}"
    );
    let tap = text(&call(&agent, "tap", serde_json::json!({ "element": "e2" })).await);
    assert!(
        tap.starts_with("tapped button \"Tapped 0 times\".\n\nThe screen now:\n"),
        "{tap}"
    );
    let fill = call(
        &agent,
        "fill",
        serde_json::json!({ "id": "name", "text": "Ada" }),
    )
    .await;
    assert!(
        text(&fill).starts_with("filled textfield \"Your name\""),
        "{}",
        text(&fill)
    );
    let key = text(&call(&agent, "type", serde_json::json!({ "key": "return" })).await);
    assert!(key.starts_with("pressed return"), "{key}");
    let neither = call(&agent, "type", serde_json::json!({})).await;
    assert_eq!(neither.is_error, Some(true));
    let wait = call(
        &agent,
        "wait",
        serde_json::json!({ "text": "Hello, rig!", "timeout": 2 }),
    )
    .await;
    assert_ne!(wait.is_error, Some(true), "{}", text(&wait));

    let stop = text(&call(&agent, "stop", serde_json::json!({})).await);
    assert!(stop.starts_with("Stopping run"), "{stop}");
    for _ in 0..100 {
        let again = call(&agent, "stop", serde_json::json!({})).await;
        if again.is_error == Some(true) {
            assert!(text(&again).contains("No build or run"), "{}", text(&again));
            agent.cancel().await.unwrap();
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the run did not stop");
}

#[tokio::test]
async fn tools_say_when_rigd_is_down() {
    let repo = app_repo();
    let (server_io, client_io) = tokio::io::duplex(1 << 16);
    let server = RigMcp::new("ws://127.0.0.1:9/", "token", repo.path().to_path_buf());
    tokio::spawn(async move {
        let service = server.serve(server_io).await.unwrap();
        let _ = service.waiting().await;
    });
    let agent = ().serve(client_io).await.unwrap();
    let result = call(&agent, "build", serde_json::json!({})).await;
    assert_eq!(result.is_error, Some(true));
    assert!(
        text(&result).contains("start it with `rigd`"),
        "{}",
        text(&result)
    );
    agent.cancel().await.unwrap();
}

#[tokio::test]
async fn a_run_left_going_stops_when_the_session_ends() {
    let (_mac, pc) = paired(fixture("replay-run")).await;
    let repo = app_repo();
    let agent = agent(&pc, &repo.path().join("ios")).await;
    let run = call(&agent, "run", serde_json::json!({})).await;
    assert!(text(&run).contains("is running"), "{}", text(&run));
    // The agent's session ends without `stop`.
    agent.cancel().await.unwrap();

    let client = Client::connect(&pc.url, &pc.token).await.unwrap();
    for _ in 0..100 {
        let jobs = client.call::<JobList>(()).await.unwrap();
        let job = jobs.first().expect("the run");
        if job.status == JobStatus::Cancelled {
            return;
        }
        assert_eq!(job.status, JobStatus::Running);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the run kept going after the session ended");
}

/// With a Mac paired too, the running Android app is the one looked at.
#[tokio::test]
async fn an_agent_drives_an_android_app() {
    let (_mac, pc) = paired_with(fixture("replay-run"), Some(Android::replay())).await;
    let repo = test_repo();
    std::fs::write(repo.path().join("gradlew"), "#!/bin/sh\n").unwrap();
    let agent = agent(&pc, repo.path()).await;
    let run = text(
        &call(
            &agent,
            "run",
            serde_json::json!({ "target": "android-emu" }),
        )
        .await,
    );
    assert!(run.contains("is running on Replay_Phone"), "{run}");

    let client = Client::connect(&pc.url, &pc.token).await.unwrap();
    let shot = client
        .call::<SimSnapshot>(SimParams::default())
        .await
        .unwrap();
    assert_eq!(shot.simulator.udid, "emulator-5554");

    let snapshot = text(&call(&agent, "snapshot", serde_json::json!({})).await);
    assert!(
        snapshot.starts_with("Replay_Phone (dev.rig.hellorig):"),
        "{snapshot}"
    );
    let tap = text(&call(&agent, "tap", serde_json::json!({ "element": "e2" })).await);
    assert!(
        tap.starts_with("tapped button \"Tapped 0 times\".\n\nThe screen now:\n"),
        "{tap}"
    );
    assert!(tap.contains("button \"Tapped 1 times\""), "{tap}");
    let fill = serde_json::json!({ "id": "name", "text": "Ada" });
    let fill = text(&call(&agent, "fill", fill).await);
    assert!(fill.contains("text \"Hello, Ada!\""), "{fill}");
    let typed = text(&call(&agent, "type", serde_json::json!({ "text": " L." })).await);
    assert!(typed.contains("text \"Hello, Ada L.!\""), "{typed}");
    let bad = call(&agent, "type", serde_json::json!({ "text": "ë" })).await;
    assert_eq!(bad.is_error, Some(true));
    let scroll = serde_json::json!({ "direction": "down" });
    let scroll = text(&call(&agent, "scroll", scroll).await);
    assert!(scroll.contains("text \"The end\""), "{scroll}");
    let wait = call(&agent, "wait", serde_json::json!({ "text": "the end" })).await;
    assert_ne!(wait.is_error, Some(true), "{}", text(&wait));
    agent.cancel().await.unwrap();
}
