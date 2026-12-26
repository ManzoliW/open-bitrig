//! MCP stdio server: rig's tools for coding agents. An agent on any OS
//! builds the Apple app it is editing on a Mac (`build`), runs it on
//! a simulator (`run`), looks at it (`screenshot`), reads its output
//! (`logs`) and stops it (`stop`). It reads the app's screen as
//! accessibility elements (`snapshot`) and drives it (`tap`, `fill`,
//! `type`, `scroll`, `wait`). `run` also runs an Android app on an
//! emulator. `audit` checks the project for known store problems. Each tool
//! call is a short connection to the local `rigd`, which does the work or
//! has a paired machine do it.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use rig_core::audit::{format_finding, headline};
use rig_core::client::{Client, ClientError};
use rig_core::diagnostics::{count, format_diagnostic};
use rig_proto::methods::{
    BuildCancel, BuildOptions, BuildStart, BuildStartParams, Diagnostic, JobDiagnostic, JobDone,
    JobDoneParams, JobGet, JobIdParams, JobInfo, JobList, JobLog, JobStatus, LAUNCH_MARK,
    NodeParams, NotificationMethod, ProjectAudit, ProjectPathParams, RunStart, RunStartParams,
    RunStop, SimAct, SimActParams, SimList, SimParams, SimScreenshot, SimSnapshot, SimWait,
    SimWaitParams, Simulator, UiAction, UiTarget,
};
use rig_proto::rpc::Notification;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerConfig};
use rmcp::{ErrorData, ServerHandler, ServiceExt, schemars, tool, tool_handler, tool_router};
use serde::Deserialize;
use tokio::sync::mpsc::UnboundedReceiver;

/// How long `run` waits after launching the app for its first output (a
/// slow Mac can take this long to start an app).
const FIRST_OUTPUT: Duration = Duration::from_secs(20);
/// Once the app printed something, how long `run` keeps collecting.
const MORE_OUTPUT: Duration = Duration::from_secs(1);
/// A screenshot whose content (between the status bar and the home
/// indicator) is this dark, as a share of near-black pixels, gets
/// [`DARK_HINT`]. Dark-mode apps still light more than half a percent.
const DARK_SHARE: f64 = 0.995;
const DARK_HINT: &str = ": the screen is entirely black. The app may still be \
starting (try again in a few seconds), or this Mac cannot draw the simulator's screen (older \
Macs run the iOS 26 simulator but draw it black); `logs` shows whether the app is running.";
const DARK_HINT_ANDROID: &str = ": the screen is entirely black. The app (or the emulator) may \
still be starting: try again in a few seconds; `logs` shows whether the app is running.";
/// Log lines shown when a build fails without diagnostics.
const LOG_TAIL: usize = 40;
/// Default for `logs`.
const LOGS_DEFAULT: usize = 100;

const INSTRUCTIONS: &str = "rig builds and runs this project's Apple app on a Mac and its \
Android app on an emulator: on this machine when it has Xcode or the Android SDK, or on a \
paired one (when several could, name one as `node`). After editing Swift code, call `build` to \
compile it there: errors come back as path:line:col, relative to the working folder. Call \
`run` to build, install and launch the app on an iOS simulator (or, with target \
`android-emu`, on an Android emulator: the build errors come back the same way), then \
`screenshot` to see its screen and `logs` for its output (`print`, or logcat on Android). \
Running again replaces the earlier run; call `stop` when you are done with the app (it also \
stops when this session ends). Builds can take minutes, and wait for others on their machine. \
`audit` checks the project's files for known App Store and Google Play problems, without a \
Mac. To check a layout on Apple's foldable iPhone Duo, `run` with device `iphone-duo` runs the app on two \
simulators standing in for its cover and inner displays (layout only), and `screenshot` takes \
display `cover` or `inner`. `snapshot` lists the running app's accessibility elements \
(`button \"Save\" [ref=e4]`); `tap` and `fill` take a ref, the text an element shows, or its \
accessibility id, `type` types or presses a key in the focused field, `scroll` moves a scroll \
view, and `wait` waits for text to appear or go. These work even where the simulator's screen \
draws black (old Macs). On Android they read and drive whatever is in front, system dialogs \
included; there `id` is the view's resource id, points are pixels as in `screenshot`, and only \
ASCII can be typed.";

/// How long after an action its result is looked at: the app redraws.
const SETTLE: Duration = Duration::from_millis(500);

/// The MCP server. Each tool call connects to `rigd` at `url` with `token`.
#[derive(Clone)]
pub struct RigMcp {
    url: String,
    token: String,
    /// Relative paths in arguments and diagnostics are against this folder.
    cwd: PathBuf,
    /// Runs this session started, stopped when it ends.
    runs: Arc<Mutex<Vec<String>>>,
    keep_runs: bool,
    tool_router: ToolRouter<Self>,
}

/// Serves `server` on stdin and stdout until the client leaves.
pub async fn serve_stdio(server: RigMcp) -> anyhow::Result<()> {
    serve(server, rmcp::transport::stdio()).await
}

/// Serves `server` on `transport` until the client leaves, then stops the
/// apps its `run` calls left running: an agent's session is over, and
/// agents often leave the app up "for the user" (see decision 007).
pub async fn serve<T, E, A>(server: RigMcp, transport: T) -> anyhow::Result<()>
where
    T: rmcp::transport::IntoTransport<rmcp::RoleServer, E, A>,
    E: std::error::Error + Send + Sync + 'static,
{
    let leftover = server.clone();
    let service = server.serve(transport).await?;
    let waited = service.waiting().await;
    leftover.stop_runs().await;
    waited?;
    Ok(())
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub struct BuildArgs {
    /// The project folder (holding the .xcodeproj, .xcworkspace or
    /// Package.swift), absolute or relative to the working folder. Default:
    /// the working folder.
    #[serde(default)]
    pub path: Option<String>,
    /// The scheme. Default: the project's only scheme, or the one named
    /// after the project.
    #[serde(default)]
    pub scheme: Option<String>,
    /// `Debug` (the default) or `Release`.
    #[serde(default)]
    pub configuration: Option<String>,
    /// The machine's name. Default: the only one that can do it.
    #[serde(default)]
    pub node: Option<String>,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub struct RunArgs {
    /// The project folder, as for `build` (for Android, the folder with
    /// `gradlew`). Default: the working folder.
    #[serde(default)]
    pub path: Option<String>,
    /// The scheme. Default: as for `build`. For Android, the Gradle module
    /// (default: the app module).
    #[serde(default)]
    pub scheme: Option<String>,
    /// `Debug` (the default) or `Release`.
    #[serde(default)]
    pub configuration: Option<String>,
    /// The simulator's name (such as `iPhone 17`) or UDID, or an Android
    /// device's name or id (such as `emulator-5554`). Default: a booted
    /// iPhone, else the newest iPhone; for Android, a booted emulator.
    #[serde(default)]
    pub simulator: Option<String>,
    /// `ios-sim` (an iOS simulator), `android-emu` (an Android emulator) or
    /// `android-device` (somebody's phone, connected to the machine).
    /// Default: what the folder holds, else `ios-sim` when a Mac can run
    /// it, else `android-emu`.
    #[serde(default)]
    pub target: Option<String>,
    /// `iphone-duo` emulates Apple's foldable iPhone Duo for layout testing:
    /// the app runs on two iOS simulators at once, a small iPhone for its
    /// cover display (compact width) and an iPad mini for its inner display
    /// (regular width). `screenshot` with `display` shows either. Layout
    /// only: no hinge events or Duo-only APIs.
    #[serde(default)]
    pub device: Option<String>,
    /// The machine's name. Default: the only one that can do it.
    #[serde(default)]
    pub node: Option<String>,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub struct ScreenshotArgs {
    /// The simulator's or Android device's name or id. Default: the one the
    /// newest `run` used, else the booted one.
    #[serde(default)]
    pub simulator: Option<String>,
    /// For an emulated iPhone Duo run (`run` with `device: "iphone-duo"`):
    /// `cover` (the folded phone, the default) or `inner` (unfolded).
    #[serde(default)]
    pub display: Option<String>,
    /// The machine's name. Default: the only one that can do it.
    #[serde(default)]
    pub node: Option<String>,
}

/// Which app's screen: the same as `screenshot`'s.
#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub struct ScreenArgs {
    /// The simulator's or Android device's name or id. Default: the one
    /// the newest `run` used, else the booted one.
    #[serde(default)]
    pub simulator: Option<String>,
    /// For an emulated iPhone Duo run: `cover` (the default) or `inner`.
    #[serde(default)]
    pub display: Option<String>,
    /// The machine's name. Default: the only one that can do it.
    #[serde(default)]
    pub node: Option<String>,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub struct TapArgs {
    /// A ref from `snapshot` (such as `e4`), or text the element shows
    /// (its whole label first, then part of it; case ignored).
    #[serde(default)]
    pub element: Option<String>,
    /// The element's accessibility identifier (Android: resource id),
    /// instead of `element`.
    #[serde(default)]
    pub id: Option<String>,
    /// A point on the screen in points (Android: pixels) from the top
    /// left, instead of `element` (with `y`).
    #[serde(default)]
    pub x: Option<f64>,
    #[serde(default)]
    pub y: Option<f64>,
    #[serde(flatten)]
    pub screen: ScreenArgs,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub struct FillArgs {
    /// The text field: a ref from `snapshot`, or text it shows (such as
    /// its placeholder).
    #[serde(default)]
    pub element: Option<String>,
    /// The field's accessibility identifier (Android: resource id),
    /// instead of `element`.
    #[serde(default)]
    pub id: Option<String>,
    /// The field's new text. Android: one line of ASCII.
    pub text: String,
    #[serde(flatten)]
    pub screen: ScreenArgs,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub struct TypeArgs {
    /// Text to type into the field that has the keyboard focus. Android:
    /// one line of ASCII.
    #[serde(default)]
    pub text: Option<String>,
    /// Or a key to press there: `return`, `delete`, `tab`, `space`, or
    /// `escape` (hides the keyboard); on Android also `back`.
    #[serde(default)]
    pub key: Option<String>,
    #[serde(flatten)]
    pub screen: ScreenArgs,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub struct ScrollArgs {
    /// `up`, `down`, `left` or `right`: which way the content moves into
    /// view (`down` shows what is below).
    pub direction: String,
    /// An element in the scroll view to move (ref or text). Default: the
    /// largest scroll view on screen.
    #[serde(default)]
    pub element: Option<String>,
    #[serde(flatten)]
    pub screen: ScreenArgs,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub struct WaitArgs {
    /// Text to wait for, in any element's label or value (case ignored).
    pub text: String,
    /// Wait for it to go away instead.
    #[serde(default)]
    pub gone: bool,
    /// Seconds. Default: 10; at most 120.
    #[serde(default)]
    pub timeout: Option<f64>,
    #[serde(flatten)]
    pub screen: ScreenArgs,
}

impl TapArgs {
    fn target(&self) -> Result<UiTarget, String> {
        target(self.element.as_deref(), self.id.as_deref(), self.x, self.y)
    }
}

/// The element named by one of `element`, `id`, or `x` and `y`.
fn target(
    element: Option<&str>,
    id: Option<&str>,
    x: Option<f64>,
    y: Option<f64>,
) -> Result<UiTarget, String> {
    let target = match (element, id) {
        (Some(element), _) => UiTarget::parse(element),
        (None, Some(id)) => UiTarget {
            id: Some(id.to_owned()),
            ..UiTarget::default()
        },
        (None, None) => UiTarget {
            x,
            y,
            ..UiTarget::default()
        },
    };
    if target.is_set() {
        Ok(target)
    } else {
        Err(
            "say which element: `element` (a ref from `snapshot`, or its text), `id`, or `x` \
             and `y`"
                .to_owned(),
        )
    }
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub struct NodeArgs {
    /// The machine's name. Default: the only one that can do it.
    #[serde(default)]
    pub node: Option<String>,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub struct LogsArgs {
    /// The job id that `build` or `run` gave. Default: the newest job.
    #[serde(default)]
    pub job: Option<String>,
    /// How many lines from the end. Default: 100.
    #[serde(default)]
    pub lines: Option<usize>,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub struct StopArgs {
    /// The job id. Default: the newest build or run still going.
    #[serde(default)]
    pub job: Option<String>,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub struct AuditArgs {
    /// The project folder (iOS, Android or both), absolute or relative to
    /// the working folder. Default: the working folder.
    #[serde(default)]
    pub path: Option<String>,
}

type ToolResult = Result<CallToolResult, ErrorData>;

/// A rig failure the agent should read (rigd down, no Mac paired, ...): a
/// tool result marked as an error, not a protocol error.
fn failed(message: impl Into<String>) -> ToolResult {
    Ok(CallToolResult::error(vec![ContentBlock::text(message)]))
}

fn text(message: impl Into<String>) -> ToolResult {
    Ok(CallToolResult::success(vec![ContentBlock::text(message)]))
}

#[tool_router]
impl RigMcp {
    pub fn new(url: impl Into<String>, token: impl Into<String>, cwd: PathBuf) -> Self {
        Self {
            url: url.into(),
            token: token.into(),
            cwd,
            runs: Arc::default(),
            keep_runs: false,
            tool_router: Self::tool_router(),
        }
    }

    /// Leaves its runs going when it ends: in a shared thread a session
    /// lasts one turn, and the members look at the app after it.
    #[must_use]
    pub fn keeping_runs(mut self) -> Self {
        self.keep_runs = true;
        self
    }

    #[tool(
        description = "Build the Apple project on this Mac or the paired one (syncing changed \
files first) and wait for the result: success, or the errors and warnings as path:line:col."
    )]
    async fn build(&self, Parameters(args): Parameters<BuildArgs>) -> ToolResult {
        let client = match self.connect().await {
            Ok(client) => client,
            Err(e) => return failed(e),
        };
        let result = self.build_with(&client, args).await;
        client.close().await;
        result
    }

    #[tool(
        description = "Build the app for an iOS simulator (or, with target `android-emu`, for \
an Android emulator), on this machine or a paired one, install it and launch it. Returns \
once the app is running (with its first output) or the build failed (with the errors). The \
app keeps running until `stop` or the next `run`."
    )]
    async fn run(&self, Parameters(args): Parameters<RunArgs>) -> ToolResult {
        let client = match self.connect().await {
            Ok(client) => client,
            Err(e) => return failed(e),
        };
        let result = self.run_with(&client, args).await;
        client.close().await;
        result
    }

    #[tool(
        description = "A PNG of an iOS simulator's, Android emulator's or device's screen: by \
default, the one the newest `run` used."
    )]
    async fn screenshot(&self, Parameters(args): Parameters<ScreenshotArgs>) -> ToolResult {
        let client = match self.connect().await {
            Ok(client) => client,
            Err(e) => return failed(e),
        };
        // Left out: the simulator of the newest run, which is what an agent
        // that just called `run` wants to see.
        let jobs = if args.simulator.is_none() {
            client.call::<JobList>(()).await.unwrap_or_default()
        } else {
            Vec::new()
        };
        let mut node = args.node;
        let simulator = match (args.simulator, args.display.as_deref()) {
            (Some(simulator), _) => Some(simulator),
            (None, Some(display)) => match duo_display(&jobs, node.as_deref(), display) {
                Ok(udid) => Some(udid),
                Err(e) => {
                    client.close().await;
                    return failed(e);
                }
            },
            (None, None) => jobs
                .into_iter()
                .filter(|job| node.as_ref().is_none_or(|node| *node == job.node))
                .find_map(|job| job.simulator.map(|s| (job.node, s.udid)))
                .map(|(on, udid)| {
                    node = Some(on);
                    udid
                }),
        };
        let shot = client
            .call::<SimScreenshot>(SimParams { node, simulator })
            .await;
        client.close().await;
        match shot {
            Ok(shot) => {
                let mut caption = format!("{} ({})", shot.simulator.name, shot.simulator.runtime);
                if BASE64
                    .decode(&shot.png)
                    .ok()
                    .and_then(|png| dark_share(&png))
                    .is_some_and(|share| share >= DARK_SHARE)
                {
                    caption.push_str(if shot.simulator.is_android() {
                        DARK_HINT_ANDROID
                    } else {
                        DARK_HINT
                    });
                }
                Ok(CallToolResult::success(vec![
                    ContentBlock::text(caption),
                    ContentBlock::image(shot.png, "image/png"),
                ]))
            }
            Err(e) => failed(e.to_string()),
        }
    }

    #[tool(
        description = "The iOS simulators and the Android emulators and devices of this \
machine and the paired ones, and which are booted."
    )]
    async fn simulators(&self, Parameters(args): Parameters<NodeArgs>) -> ToolResult {
        let client = match self.connect().await {
            Ok(client) => client,
            Err(e) => return failed(e),
        };
        let list = client
            .call::<SimList>(NodeParams {
                node: args.node,
                platform: None,
            })
            .await;
        client.close().await;
        match list {
            Ok(list) if list.is_empty() => text(
                "No simulators or Android devices. For iOS, install the iOS platform on the \
Mac: Xcode › Settings › Components, or `xcodebuild -downloadPlatform iOS`. For Android, create \
an emulator in Android Studio › Device Manager.",
            ),
            Ok(list) => text(format_simulators(&list)),
            Err(e) => failed(e.to_string()),
        }
    }

    #[tool(
        description = "The running app's screen (iOS or Android) as a list of accessibility elements, one \
per line, such as `button \"Save\" [ref=e4]` or `textfield \"Name\" value=\"Ada\" [ref=e2] \
focused`. Refs name elements in `tap` and `fill` until the next snapshot. The app must have \
been started with `run`. Cheaper than a screenshot, and works when the screen draws black."
    )]
    async fn snapshot(&self, Parameters(args): Parameters<ScreenArgs>) -> ToolResult {
        let client = match self.connect().await {
            Ok(client) => client,
            Err(e) => return failed(e),
        };
        let result = match screen_params(&client, &args).await {
            Ok(params) => match client.call::<SimSnapshot>(params).await {
                Ok(shot) => text(format!(
                    "{} ({}):\n{}",
                    shot.simulator.name, shot.tree.app, shot.tree
                )),
                Err(e) => failed(e.to_string()),
            },
            Err(e) => failed(e),
        };
        client.close().await;
        result
    }

    #[tool(
        description = "Tap an element of the running app (its default action: a button's, \
a row's, a switch's; a text field takes the keyboard focus), by a ref from `snapshot`, the text \
it shows, its accessibility id, or a point. Returns what was done and the screen after."
    )]
    async fn tap(&self, Parameters(args): Parameters<TapArgs>) -> ToolResult {
        match args.target() {
            Ok(target) => self.act(&args.screen, UiAction::Tap { target }).await,
            Err(e) => failed(e),
        }
    }

    #[tool(
        description = "Replace the text of a text field in the running app, as typing \
over it would (the app sees each change). Returns the screen after."
    )]
    async fn fill(&self, Parameters(args): Parameters<FillArgs>) -> ToolResult {
        match target(args.element.as_deref(), args.id.as_deref(), None, None) {
            Ok(target) => {
                let action = UiAction::Fill {
                    target,
                    text: args.text,
                };
                self.act(&args.screen, action).await
            }
            Err(e) => failed(e),
        }
    }

    #[tool(
        name = "type",
        description = "Type text, or press a key (`return` submits), in the running app's \
focused text field. Returns the screen after."
    )]
    async fn type_text(&self, Parameters(args): Parameters<TypeArgs>) -> ToolResult {
        let action = match (args.text, args.key) {
            (Some(text), None) => UiAction::Type { text },
            (None, Some(key)) => UiAction::Press { key },
            _ => return failed("give either `text` or `key`"),
        };
        self.act(&args.screen, action).await
    }

    #[tool(
        description = "Scroll the running app most of a page: in an element's scroll view, \
or the largest one on screen. Returns the screen after."
    )]
    async fn scroll(&self, Parameters(args): Parameters<ScrollArgs>) -> ToolResult {
        let action = UiAction::Scroll {
            target: args.element.as_deref().map(UiTarget::parse),
            direction: args.direction,
        };
        self.act(&args.screen, action).await
    }

    #[tool(
        description = "Wait until the running app shows some text (or, with `gone`, no \
longer does), up to `timeout` seconds. Returns the screen then."
    )]
    async fn wait(&self, Parameters(args): Parameters<WaitArgs>) -> ToolResult {
        let timeout_ms = match args.timeout {
            Some(s) if s.is_finite() && s > 0.0 => Some((s * 1000.0) as u64),
            Some(_) => return failed("`timeout` is seconds, more than 0"),
            None => None,
        };
        let client = match self.connect().await {
            Ok(client) => client,
            Err(e) => return failed(e),
        };
        let result = match screen_params(&client, &args.screen).await {
            Ok(params) => {
                let wait = SimWaitParams {
                    node: params.node,
                    simulator: params.simulator,
                    text: args.text,
                    gone: args.gone,
                    timeout_ms,
                };
                match client.call::<SimWait>(wait).await {
                    Ok(shot) => text(format!("The screen now:\n{}", shot.tree)),
                    Err(e) => failed(e.to_string()),
                }
            }
            Err(e) => failed(e),
        };
        client.close().await;
        result
    }

    #[tool(
        description = "The log of a build or run: build output, then the app's output \
for a run. Default: the newest job, last 100 lines."
    )]
    async fn logs(&self, Parameters(args): Parameters<LogsArgs>) -> ToolResult {
        let client = match self.connect().await {
            Ok(client) => client,
            Err(e) => return failed(e),
        };
        let result = logs_with(&client, &self.cwd, args).await;
        client.close().await;
        result
    }

    #[tool(
        description = "Check the iOS and Android app in a folder for problems that commonly get \
it refused at upload or rejected in review: versions, IDs, icon, SDK levels, usage descriptions, \
privacy manifest, permissions, placeholder text, local URLs. Reads files on this machine only; \
needs no Mac and no store account. Each finding has an id, a place and a fix: fix them and call \
it again. No findings does not mean a store will accept the app."
    )]
    async fn audit(&self, Parameters(args): Parameters<AuditArgs>) -> ToolResult {
        let client = match self.connect().await {
            Ok(client) => client,
            Err(e) => return failed(e),
        };
        let path = self.project(args.path);
        let report = client
            .call::<ProjectAudit>(ProjectPathParams { path })
            .await;
        client.close().await;
        match report {
            Ok(report) => {
                let mut out = format!("{}.", headline(&report));
                for finding in &report.findings {
                    out.push('\n');
                    out.push_str(&format_finding(finding, Some(&self.cwd)));
                }
                text(out)
            }
            Err(e) => failed(e.to_string()),
        }
    }

    #[tool(description = "Stop a running app (a `run`), or cancel a build.")]
    async fn stop(&self, Parameters(args): Parameters<StopArgs>) -> ToolResult {
        let client = match self.connect().await {
            Ok(client) => client,
            Err(e) => return failed(e),
        };
        let result = stop_with(&client, args).await;
        client.close().await;
        result
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for RigMcp {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("rig", env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS)
    }
}

impl RigMcp {
    /// Stops this session's runs that are still going (a replaced or
    /// finished one is simply refused).
    async fn stop_runs(&self) {
        let runs = std::mem::take(&mut *self.runs.lock().unwrap_or_else(|e| e.into_inner()));
        if runs.is_empty() || self.keep_runs {
            return;
        }
        let Ok(client) = self.connect().await else {
            return;
        };
        for job_id in runs {
            if client
                .call::<RunStop>(JobIdParams {
                    job_id: job_id.clone(),
                })
                .await
                .is_ok()
            {
                tracing::info!(job = %job_id, "stopped the run this MCP session left");
            }
        }
        client.close().await;
    }

    /// Does `action`, then looks at the screen once the app has redrawn.
    async fn act(&self, screen: &ScreenArgs, action: UiAction) -> ToolResult {
        let client = match self.connect().await {
            Ok(client) => client,
            Err(e) => return failed(e),
        };
        let result = async {
            let params = screen_params(&client, screen).await?;
            let acted = client
                .call::<SimAct>(SimActParams {
                    node: params.node.clone(),
                    simulator: params.simulator.clone(),
                    action,
                })
                .await
                .map_err(|e| e.to_string())?;
            tokio::time::sleep(SETTLE).await;
            let params = SimParams {
                node: acted.simulator.node.or(params.node),
                simulator: Some(acted.simulator.udid),
            };
            Ok::<_, String>(match client.call::<SimSnapshot>(params).await {
                Ok(shot) => format!("{}.\n\nThe screen now:\n{}", acted.done, shot.tree),
                Err(_) => format!("{}.", acted.done),
            })
        }
        .await;
        client.close().await;
        match result {
            Ok(message) => text(message),
            Err(e) => failed(e),
        }
    }

    async fn connect(&self) -> Result<Client, String> {
        match Client::connect(&self.url, &self.token).await {
            Ok(client) => Ok(client),
            Err(e) if e.is_connection_refused() => Err(format!(
                "rigd is not running ({}); start it with `rigd`",
                self.url
            )),
            Err(ClientError::Rpc(e)) => Err(format!("rigd refused the local token: {e}")),
            Err(e) => Err(e.to_string()),
        }
    }

    fn project(&self, path: Option<String>) -> String {
        let path = match path {
            Some(path) => self.cwd.join(path),
            None => self.cwd.clone(),
        };
        std::path::absolute(&path)
            .unwrap_or(path)
            .to_string_lossy()
            .into_owned()
    }

    async fn build_with(&self, client: &Client, args: BuildArgs) -> ToolResult {
        let Some(mut notes) = client.take_notifications() else {
            return failed("notifications already taken");
        };
        let job = client
            .call::<BuildStart>(BuildStartParams {
                path: self.project(args.path),
                node: args.node,
                build: BuildOptions {
                    scheme: args.scheme,
                    configuration: args.configuration,
                    ..BuildOptions::default()
                },
            })
            .await;
        let job = match job {
            Ok(job) => job,
            Err(e) => return failed(e.to_string()),
        };
        let seen = match watch(&mut notes, &job.id, false).await {
            Ok(seen) => seen,
            Err(e) => return failed(format!("{e} (job {})", job.id)),
        };
        let done = seen.done.as_ref().expect("watch waits for job.done");
        let mut out = format!(
            "{} on {} (job {}): {}",
            job.title,
            job.node,
            job.id,
            summary("Build", done)
        );
        push_diagnostics(&mut out, &seen.diagnostics, &self.cwd);
        if done.status == JobStatus::Failed && seen.diagnostics.is_empty() {
            push_tail(&mut out, "The end of the log", &seen.log, LOG_TAIL);
        }
        text(out)
    }

    async fn run_with(&self, client: &Client, args: RunArgs) -> ToolResult {
        let Some(mut notes) = client.take_notifications() else {
            return failed("notifications already taken");
        };
        let job = client
            .call::<RunStart>(RunStartParams {
                path: self.project(args.path),
                node: args.node,
                simulator: args.simulator,
                target: args.target,
                device: args.device,
                build: BuildOptions {
                    scheme: args.scheme,
                    configuration: args.configuration,
                    ..BuildOptions::default()
                },
            })
            .await;
        let job = match job {
            Ok(job) => job,
            Err(e) => return failed(e.to_string()),
        };
        self.runs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(job.id.clone());
        let seen = match watch(&mut notes, &job.id, true).await {
            Ok(seen) => seen,
            Err(e) => return failed(format!("{e} (job {})", job.id)),
        };
        let on = match (&job.duo, &job.simulator) {
            (Some(duo), _) => format!(
                "an emulated iPhone Duo (cover display: {}, inner display: {}; layout only)",
                duo.cover.name, duo.inner.name
            ),
            (None, Some(s)) => format!("{} ({})", s.name, s.runtime),
            (None, None) => job.node.clone(),
        };
        let output = seen.app_output();
        let mut out = match (&seen.done, seen.launched) {
            (None, _) => format!(
                "{} is running on {on} (job {}).",
                job.title.split(" on ").next().unwrap_or(&job.title),
                job.id
            ),
            (Some(done), true) => format!(
                "The app started on {on} and has stopped (job {}): {}",
                job.id,
                summary("Run", done)
            ),
            (Some(done), false) => format!(
                "{} on {on} (job {}): {}",
                job.title,
                job.id,
                summary("Run", done)
            ),
        };
        push_diagnostics(&mut out, &seen.diagnostics, &self.cwd);
        if seen.launched {
            if output.trim().is_empty() {
                out.push_str(&format!(
                    "\nThe app has printed nothing in its first {} s (many apps print \
nothing; its screen may still be appearing).",
                    FIRST_OUTPUT.as_secs()
                ));
            } else {
                push_tail(&mut out, "The app's output so far", &output, LOG_TAIL);
            }
            if seen.done.is_none() {
                out.push_str(&format!(
                    "\n`screenshot` shows its screen, `logs` (job {}) its later output. Call \
`stop` when you are done with it (it also stops when this session ends).",
                    job.id
                ));
            }
        } else if seen.diagnostics.is_empty() {
            push_tail(&mut out, "The end of the log", &seen.log, LOG_TAIL);
        }
        text(out)
    }
}

async fn logs_with(client: &Client, cwd: &Path, args: LogsArgs) -> ToolResult {
    let id = match args.job {
        Some(id) => id,
        None => match client.call::<JobList>(()).await {
            Ok(jobs) => match jobs.into_iter().next() {
                Some(job) => job.id,
                None => return failed("No builds or runs yet."),
            },
            Err(e) => return failed(e.to_string()),
        },
    };
    let detail = match client.call::<JobGet>(JobIdParams { job_id: id }).await {
        Ok(detail) => detail,
        Err(e) => return failed(e.to_string()),
    };
    let mut out = format!(
        "Job {} ({}: {}) {}",
        detail.info.id,
        detail.info.kind,
        detail.info.title,
        state(&detail.info)
    );
    push_diagnostics(&mut out, &detail.diagnostics, cwd);
    let lines = args.lines.unwrap_or(LOGS_DEFAULT).max(1);
    push_tail(&mut out, "Log", &detail.log, lines);
    text(out)
}

async fn stop_with(client: &Client, args: StopArgs) -> ToolResult {
    let jobs = match client.call::<JobList>(()).await {
        Ok(jobs) => jobs,
        Err(e) => return failed(e.to_string()),
    };
    let job = match args.job {
        Some(id) => match jobs.into_iter().find(|job| job.id == id) {
            Some(job) => job,
            None => return failed(format!("No job {id}.")),
        },
        None => match jobs.into_iter().find(|job| !job.status.is_finished()) {
            Some(job) => job,
            None => return failed("No build or run is going."),
        },
    };
    if job.status.is_finished() {
        return failed(format!("Job {} has already ended.", job.id));
    }
    let params = JobIdParams {
        job_id: job.id.clone(),
    };
    let (call, what) = if job.kind == "run" {
        (client.call::<RunStop>(params).await, "Stopping run")
    } else {
        (client.call::<BuildCancel>(params).await, "Cancelling build")
    };
    match call {
        Ok(()) => text(format!("{what} {} ({}).", job.id, job.title)),
        Err(e) => failed(e.to_string()),
    }
}

/// What a job said while it was watched.
#[derive(Debug, Default)]
struct Seen {
    log: String,
    diagnostics: Vec<Diagnostic>,
    /// `None` when watching stopped once the app was running.
    done: Option<JobDoneParams>,
    /// The launch mark was in the log.
    launched: bool,
}

impl Seen {
    /// The log after the launch mark.
    fn app_output(&self) -> String {
        match self.log.find(LAUNCH_MARK) {
            Some(at) => self.log[at..]
                .split_once('\n')
                .map(|(_, rest)| rest.to_owned())
                .unwrap_or_default(),
            None => String::new(),
        }
    }
}

/// Collects a job's notifications until `job.done`; with `until_running`,
/// also stops once the app was launched and printed something (plus
/// [`MORE_OUTPUT`]), or [`FIRST_OUTPUT`] after the launch if it printed
/// nothing.
async fn watch(
    notes: &mut UnboundedReceiver<Notification>,
    id: &str,
    until_running: bool,
) -> Result<Seen, String> {
    let mut seen = Seen::default();
    let settle = tokio::time::sleep(Duration::MAX);
    tokio::pin!(settle);
    let mut deadline = None;
    let mut printed = false;
    loop {
        tokio::select! {
            note = notes.recv() => {
                let Some(note) = note else {
                    return Err("rigd closed the connection".into());
                };
                if note.params.get("job_id").and_then(|v| v.as_str()) != Some(id) {
                    continue;
                }
                match note.method.as_str() {
                    JobLog::NAME => {
                        let Ok(p) = serde_json::from_value::<<JobLog as NotificationMethod>::Params>(note.params) else { continue };
                        seen.log.push_str(&p.text);
                        if !until_running {
                            continue;
                        }
                        let now = tokio::time::Instant::now();
                        if !seen.launched && p.text.lines().any(|l| l.starts_with(LAUNCH_MARK)) {
                            seen.launched = true;
                            deadline = Some(now + FIRST_OUTPUT);
                            settle.as_mut().reset(now + FIRST_OUTPUT);
                        }
                        if let Some(deadline) = deadline
                            && !printed
                            && !seen.app_output().trim().is_empty()
                        {
                            printed = true;
                            settle.as_mut().reset((now + MORE_OUTPUT).min(deadline));
                        }
                    }
                    JobDiagnostic::NAME => {
                        if let Ok(p) = serde_json::from_value::<<JobDiagnostic as NotificationMethod>::Params>(note.params) {
                            seen.diagnostics.push(p.diagnostic);
                        }
                    }
                    JobDone::NAME => {
                        seen.done = serde_json::from_value::<<JobDone as NotificationMethod>::Params>(note.params).ok();
                        if seen.done.is_some() {
                            return Ok(seen);
                        }
                    }
                    _ => {}
                }
            }
            _ = &mut settle => return Ok(seen),
        }
    }
}

/// `Build failed in 3.2 s (1 error, 0 warnings)`, plus why when no
/// diagnostic says.
fn summary(what: &str, done: &JobDoneParams) -> String {
    let outcome = match (what, done.status) {
        ("Run", JobStatus::Succeeded) => "the app exited",
        ("Run", JobStatus::Cancelled) => "stopped",
        (_, JobStatus::Succeeded) => "succeeded",
        (_, JobStatus::Failed) => "failed",
        (_, JobStatus::Cancelled) => "cancelled",
        (_, JobStatus::Running) => "running",
    };
    let mut line = format!(
        "{what} {outcome} after {:.1} s ({}, {}).",
        done.duration_ms as f64 / 1000.0,
        count(done.errors, "error"),
        count(done.warnings, "warning"),
    );
    if let Some(error) = &done.error {
        line.push_str(&format!(" {error}"));
    }
    line
}

fn state(job: &JobInfo) -> &'static str {
    match job.status {
        JobStatus::Running => "is running.",
        JobStatus::Succeeded if job.kind == "run" => "ended: the app exited.",
        JobStatus::Succeeded => "succeeded.",
        JobStatus::Failed => "failed.",
        JobStatus::Cancelled if job.kind == "run" => "was stopped.",
        JobStatus::Cancelled => "was cancelled.",
    }
}

fn push_diagnostics(out: &mut String, diagnostics: &[Diagnostic], cwd: &Path) {
    for d in diagnostics {
        out.push('\n');
        out.push_str(&format_diagnostic(d, Some(cwd)));
    }
}

/// Appends the last `lines` lines of `log` under `title`.
fn push_tail(out: &mut String, title: &str, log: &str, lines: usize) {
    let all: Vec<&str> = log.lines().collect();
    let skip = all.len().saturating_sub(lines);
    if skip > 0 {
        out.push_str(&format!("\n{title} (last {lines} of {} lines):", all.len()));
    } else {
        out.push_str(&format!("\n{title}:"));
    }
    for line in &all[skip..] {
        out.push('\n');
        out.push_str(line);
    }
}

/// The share of a PNG's pixels that are near black (every channel under
/// 24), sampled, leaving out the top 6% and bottom 5% of rows (status bar,
/// home indicator); `None` if it does not decode.
fn dark_share(png_bytes: &[u8]) -> Option<f64> {
    let decoder = png::Decoder::new(std::io::Cursor::new(png_bytes));
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let frame = reader.next_frame(&mut buf).ok()?;
    if frame.bit_depth != png::BitDepth::Eight {
        return None;
    }
    let channels = match frame.color_type {
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Indexed => return None,
    };
    let colour = channels.min(3);
    let row = frame.line_size;
    let height = frame.height as usize;
    let (top, bottom) = (height * 6 / 100, height * 95 / 100);
    let pixels = buf[top * row..bottom * row]
        .chunks_exact(row)
        .flat_map(|line| line.chunks_exact(channels));
    let (mut dark, mut seen) = (0usize, 0usize);
    for pixel in pixels.step_by(7) {
        seen += 1;
        if pixel[..colour].iter().all(|&c| c < 24) {
            dark += 1;
        }
    }
    (seen > 0).then_some(dark as f64 / seen as f64)
}

/// The simulator a screen tool is for: the one named, or the Duo
/// display's; else rigd picks (the newest run's, else the booted one).
async fn screen_params(client: &Client, args: &ScreenArgs) -> Result<SimParams, String> {
    let simulator = match (&args.simulator, &args.display) {
        (Some(simulator), _) => Some(simulator.clone()),
        (None, Some(display)) => {
            let jobs = client.call::<JobList>(()).await.unwrap_or_default();
            Some(duo_display(&jobs, args.node.as_deref(), display)?)
        }
        (None, None) => None,
    };
    Ok(SimParams {
        node: args.node.clone(),
        simulator,
    })
}

/// The simulator showing `display` (`cover`, `inner`) of the newest
/// emulated iPhone Duo run.
pub fn duo_display(jobs: &[JobInfo], node: Option<&str>, display: &str) -> Result<String, String> {
    let duo = jobs
        .iter()
        .filter(|job| node.is_none_or(|node| node == job.node))
        .find_map(|job| job.duo.as_ref())
        .ok_or(
            "`display` is for an emulated iPhone Duo run; start one with `run` and device \
                `iphone-duo`",
        )?;
    duo.display(display)
        .map(|s| s.udid.clone())
        .ok_or_else(|| format!("no display {display:?}; use `cover` or `inner`"))
}

fn format_simulators(list: &[Simulator]) -> String {
    list.iter()
        .map(|s| {
            let booted = if s.is_booted() { ", booted" } else { "" };
            let runtime = if s.runtime.is_empty() {
                s.platform.as_str()
            } else {
                s.runtime.as_str()
            };
            let on = s
                .node
                .as_ref()
                .map_or_else(String::new, |n| format!(" on {n}"));
            let phone = if s.physical { ", a real device" } else { "" };
            format!("{} ({runtime}{booted}{phone}) {}{on}", s.name, s.udid)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod skills_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screenshot_display_picks_the_duo_simulator() {
        let sim = |udid: &str| Simulator {
            udid: udid.into(),
            name: udid.into(),
            runtime: "iOS 26.2".into(),
            state: "Booted".into(),
            platform: "ios".into(),
            physical: false,
            node: None,
        };
        let job = |id: &str, duo: bool| JobInfo {
            started_by: None,
            id: id.into(),
            kind: "run".into(),
            project: "/p".into(),
            node: "mac".into(),
            title: "App".into(),
            status: JobStatus::Running,
            started_ms: 0,
            duration_ms: None,
            errors: 0,
            warnings: 0,
            simulator: Some(sim("C")),
            duo: duo.then(|| rig_proto::methods::DuoSimulators {
                cover: sim("C"),
                inner: sim("I"),
            }),
            queued: None,
        };
        let jobs = [job("2", false), job("1", true)];
        assert_eq!(duo_display(&jobs, None, "inner").unwrap(), "I");
        assert_eq!(duo_display(&jobs, None, "Cover").unwrap(), "C");
        assert!(
            duo_display(&jobs, None, "side")
                .unwrap_err()
                .contains("cover")
        );
        assert!(duo_display(&jobs, Some("other"), "inner").is_err());
        assert!(
            duo_display(&jobs[..1], None, "inner")
                .unwrap_err()
                .contains("iphone-duo")
        );
    }

    fn png(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 3]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        let data: Vec<u8> = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .flat_map(|(x, y)| pixel(x, y))
            .collect();
        writer.write_image_data(&data).unwrap();
        drop(writer);
        out
    }

    #[test]
    fn black_screens_are_noticed() {
        // Black but for the status bar and home indicator.
        let black = png(100, 200, |_, y| {
            if !(4..195).contains(&y) {
                [255; 3]
            } else {
                [0; 3]
            }
        });
        assert!(dark_share(&black).unwrap() >= DARK_SHARE);
        // A dark-mode app with one line of light text.
        let dark_app = png(100, 200, |x, y| {
            if (90..94).contains(&y) && (20..80).contains(&x) {
                [230; 3]
            } else {
                [10; 3]
            }
        });
        assert!(dark_share(&dark_app).unwrap() < DARK_SHARE);
        let light_app = png(100, 200, |_, _| [255; 3]);
        assert!(dark_share(&light_app).unwrap() < DARK_SHARE);
        assert_eq!(dark_share(b"not a png"), None);

        // Real screens: the 2012 MacBook Pro's iOS 26 simulator, and
        // HelloRig on a current Mac (CI).
        let fixture = |name: &str| {
            std::fs::read(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("fixtures")
                    .join(name),
            )
            .unwrap()
        };
        assert!(dark_share(&fixture("black-2012-mac.png")).unwrap() >= DARK_SHARE);
        assert!(dark_share(&fixture("hellorig.png")).unwrap() < 0.1);
    }

    #[test]
    fn app_output_follows_the_launch_mark() {
        let seen = Seen {
            log: format!("Compiling\n{LAUNCH_MARK}dev.rig.App\nstarted\ntapped 1\n"),
            ..Seen::default()
        };
        assert_eq!(seen.app_output(), "started\ntapped 1\n");
        assert_eq!(Seen::default().app_output(), "");
    }

    #[test]
    fn screen_tools_name_one_element() {
        assert_eq!(
            target(Some("e4"), None, None, None).unwrap(),
            UiTarget::by_ref("e4")
        );
        assert_eq!(
            target(Some("Save"), None, None, None).unwrap(),
            UiTarget::by_text("Save")
        );
        assert_eq!(
            target(None, Some("name"), None, None)
                .unwrap()
                .id
                .as_deref(),
            Some("name")
        );
        let point = target(None, None, Some(10.0), Some(20.0)).unwrap();
        assert_eq!((point.x, point.y), (Some(10.0), Some(20.0)));
        assert!(target(None, None, Some(10.0), None).is_err());
        assert!(target(None, None, None, None).is_err());
    }

    #[test]
    fn tails_keep_the_end() {
        let mut out = String::new();
        push_tail(&mut out, "Log", "a\nb\nc\n", 2);
        assert_eq!(out, "\nLog (last 2 of 3 lines):\nb\nc");
        let mut out = String::new();
        push_tail(&mut out, "Log", "a\n", 5);
        assert_eq!(out, "\nLog:\na");
    }

    #[test]
    fn summaries_read_plainly() {
        let done = JobDoneParams {
            job_id: "1".into(),
            status: JobStatus::Failed,
            duration_ms: 3200,
            errors: 1,
            warnings: 0,
            error: None,
        };
        assert_eq!(
            summary("Build", &done),
            "Build failed after 3.2 s (1 error, 0 warnings)."
        );
        let stopped = JobDoneParams {
            status: JobStatus::Cancelled,
            ..done
        };
        assert_eq!(
            summary("Run", &stopped),
            "Run stopped after 3.2 s (1 error, 0 warnings)."
        );
    }
}
