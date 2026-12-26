//! The Apple side of rig: finding the Xcode project in a folder, listing its
//! schemes, building it with the user's own `xcodebuild`, turning the
//! result bundle (`xcrun xcresulttool`) into diagnostics, and running the
//! app on an iOS simulator (`xcrun simctl`).
//!
//! The parsers build on every OS so their tests run everywhere; only
//! [`Xcode::Real`] calls Apple's tools, and it exists only on macOS.
//! [`Xcode::Replay`] stands in for Xcode in tests on Linux and Windows: it
//! plays back a recorded log and result bundle, simulator list and screen.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rig_proto::methods::{
    BuildOptions, Diagnostic, DuoSimulators, JobStatus, Simulator, UiAction, UiTree, XcodeList,
};
use rig_proto::presets::{DISPLAY_COVER, DISPLAY_INNER, iphone_duo};
use tokio::sync::{mpsc, oneshot};

pub mod container;
pub mod destinations;
pub mod duo;
pub mod helper;
mod limit;
pub mod list;
mod replay;
pub mod results;
pub mod sim;
#[cfg(target_os = "macos")]
mod simctl;
pub mod ui;
#[cfg(target_os = "macos")]
mod xcode;

pub use container::{Container, ContainerKind, find_container};

#[derive(Debug, thiserror::Error)]
pub enum AppleError {
    #[error("no .xcworkspace, .xcodeproj or Package.swift in {0}")]
    NoContainer(PathBuf),
    #[error("cannot run {tool}: {source}")]
    Spawn {
        tool: &'static str,
        source: std::io::Error,
    },
    #[error("{tool} failed: {message}")]
    Tool { tool: &'static str, message: String },
    #[error("unexpected output from {tool}: {message}")]
    Parse { tool: &'static str, message: String },
    #[error("{0}")]
    Choice(String),
    /// A call that waits on a simulator took too long and was killed.
    #[error("{}", limit::timeout_message(tool, *after_s, udid.as_deref()))]
    Timeout {
        tool: &'static str,
        after_s: u64,
        udid: Option<String>,
    },
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// What to build, on the node.
#[derive(Debug, Clone)]
pub struct BuildRequest {
    /// The synced project's root; diagnostic paths are made relative to it.
    pub root: PathBuf,
    /// The folder holding the Xcode project, inside `root`.
    pub dir: PathBuf,
    /// A folder of the node's own for derived data and the result bundle.
    pub work: PathBuf,
    pub options: BuildOptions,
}

/// What to launch on the node, after a build for simulator `udid`.
#[derive(Debug, Clone)]
pub struct LaunchRequest {
    /// The same folder as the build's [`BuildRequest::work`].
    pub work: PathBuf,
    /// The scheme asked for, if any: its app wins when there are several.
    pub scheme: Option<String>,
    /// Default: `Debug`, like the build.
    pub configuration: Option<String>,
    pub udid: String,
    /// Draw the app's screen on the CPU for the preview (see [`helper`]).
    pub cpu_preview: bool,
    /// Let rig read and drive the app's UI (see [`ui`]).
    pub ui_control: bool,
}

/// A screenshot's file format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageType {
    Png,
    Jpeg,
}

/// How a build (or a run) ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildOutcome {
    pub status: JobStatus,
    pub diagnostics: Vec<Diagnostic>,
    /// Why it failed when no diagnostic says so.
    pub error: Option<String>,
}

impl BuildOutcome {
    pub fn failed(error: impl ToString) -> Self {
        Self {
            status: JobStatus::Failed,
            diagnostics: Vec::new(),
            error: Some(error.to_string()),
        }
    }
}

/// Lines of build log, as they come.
pub type LogSender = mpsc::UnboundedSender<String>;

/// Who builds.
#[derive(Debug, Clone)]
pub enum Xcode {
    /// The user's Xcode, found by `xcrun`.
    #[cfg(target_os = "macos")]
    Real,
    /// Plays back a recording; see [`Xcode::replay`].
    Replay {
        fixture: PathBuf,
        line_delay: Duration,
    },
}

impl Xcode {
    /// The real Xcode on a Mac; `None` elsewhere.
    pub fn system() -> Option<Self> {
        #[cfg(target_os = "macos")]
        return Some(Xcode::Real);
        #[cfg(not(target_os = "macos"))]
        None
    }

    /// Whether it can build here. Every Mac has [`Xcode::Real`], but one
    /// with only the command line tools has no `xcodebuild` or simulators.
    pub fn is_installed(&self) -> bool {
        match self {
            #[cfg(target_os = "macos")]
            Xcode::Real => has_xcodebuild(
                std::env::var_os("DEVELOPER_DIR").map(PathBuf::from),
                Path::new("/var/db/xcode_select_link"),
                Path::new("/Applications/Xcode.app"),
            ),
            Xcode::Replay { .. } => true,
        }
    }

    /// A stand-in that replays `fixture`: a folder with `list.json`
    /// (`xcodebuild -list -json` output), `build.log` and
    /// `build-results.json` (`xcresulttool get build-results`). `@ROOT@` in
    /// them becomes the project's root. It waits `line_delay` between lines.
    pub fn replay(fixture: impl Into<PathBuf>, line_delay: Duration) -> Self {
        Xcode::Replay {
            fixture: fixture.into(),
            line_delay,
        }
    }

    /// `xcodebuild -list` for the project in `dir`.
    pub async fn list(&self, dir: &Path) -> Result<XcodeList, AppleError> {
        let container = find_container(dir)?;
        match self {
            #[cfg(target_os = "macos")]
            Xcode::Real => xcode::list(dir, &container).await,
            Xcode::Replay { fixture, .. } => replay::list(fixture, &container),
        }
    }

    /// Builds, sending log lines to `log` as they come. Dropping or firing
    /// `cancel` stops the build.
    pub async fn build(
        &self,
        request: BuildRequest,
        log: LogSender,
        cancel: oneshot::Receiver<()>,
    ) -> BuildOutcome {
        match self {
            #[cfg(target_os = "macos")]
            Xcode::Real => xcode::build(request, log, cancel).await,
            Xcode::Replay {
                fixture,
                line_delay,
            } => replay::build(fixture, *line_delay, request, log, cancel).await,
        }
    }
}

impl Xcode {
    /// The iOS simulators, newest runtime first.
    pub async fn simulators(&self) -> Result<Vec<Simulator>, AppleError> {
        match self {
            #[cfg(target_os = "macos")]
            Xcode::Real => simctl::list().await,
            Xcode::Replay { fixture, .. } => replay::simulators(fixture),
        }
    }

    /// Boots a simulator (if it is not running) and waits until it is ready.
    pub async fn boot(&self, udid: &str) -> Result<(), AppleError> {
        match self {
            #[cfg(target_os = "macos")]
            Xcode::Real => simctl::boot(udid).await,
            Xcode::Replay { fixture, .. } => replay::boot(fixture, udid),
        }
    }

    /// The simulator's screen as one image file.
    pub async fn screenshot(&self, udid: &str, kind: ImageType) -> Result<Vec<u8>, AppleError> {
        match self {
            #[cfg(target_os = "macos")]
            // The app's own CPU-drawn frame while one is running with it:
            // the simulator's screen is black on the Macs that need it.
            Xcode::Real => match helper::latest_frame(udid) {
                Some(frame) => Ok(frame),
                None => simctl::screenshot(udid, kind).await,
            },
            Xcode::Replay { fixture, .. } => replay::screenshot(fixture, udid, kind),
        }
    }

    /// The accessibility elements of the app rig runs on simulator `udid`.
    pub async fn ui_snapshot(&self, udid: &str) -> Result<UiTree, AppleError> {
        match self {
            #[cfg(target_os = "macos")]
            Xcode::Real => ui::snapshot(udid).await,
            Xcode::Replay { fixture, .. } => replay::ui_snapshot(fixture, udid),
        }
    }

    /// Does `action` in the app rig runs on simulator `udid`.
    pub async fn ui_act(&self, udid: &str, action: &UiAction) -> Result<String, AppleError> {
        match self {
            #[cfg(target_os = "macos")]
            Xcode::Real => ui::act(udid, action).await,
            Xcode::Replay { fixture, .. } => replay::ui_act(fixture, udid, action),
        }
    }

    /// `simctl list runtimes -j`, for creating a simulator.
    async fn runtimes_json(&self) -> Result<String, AppleError> {
        match self {
            #[cfg(target_os = "macos")]
            Xcode::Real => simctl::runtimes_json().await,
            Xcode::Replay { fixture, .. } => {
                Ok(std::fs::read_to_string(fixture.join("runtimes.json"))?)
            }
        }
    }

    /// Creates a simulator; returns its UDID.
    async fn create(&self, new: &sim::NewDevice) -> Result<String, AppleError> {
        match self {
            #[cfg(target_os = "macos")]
            Xcode::Real => simctl::create(new).await,
            Xcode::Replay { .. } => Err(AppleError::Tool {
                tool: "simctl create",
                message: format!("a replay cannot create {}", new.name),
            }),
        }
    }

    /// The two simulators that stand in for an emulated iPhone Duo's
    /// displays (see [`duo`]), creating one when none fits.
    pub async fn duo_stand_ins(&self) -> Result<DuoSimulators, AppleError> {
        let preset = iphone_duo();
        let mut sims = self.simulators().await?;
        let mut runtimes: Option<String> = None;
        let mut chosen = Vec::new();
        for id in [DISPLAY_COVER, DISPLAY_INNER] {
            let display = preset.display(id).expect("the Duo has both displays");
            // The inner display runs on the cover's iOS when it can.
            let runtime = chosen
                .first()
                .map(|cover: &Simulator| cover.runtime.clone());
            let runtime = runtime.as_deref();
            if runtimes.is_none() && duo::existing(&sims, display, runtime).is_none() {
                // Without the runtimes, the fallback still finds one.
                runtimes = self.runtimes_json().await.ok();
            }
            let sim = match duo::choose(&sims, runtimes.as_deref(), display, runtime)? {
                duo::StandIn::Existing(sim) => sim,
                duo::StandIn::Create(new) => {
                    let udid = self.create(&new).await?;
                    sims = self.simulators().await?;
                    sims.iter()
                        .find(|s| s.udid.eq_ignore_ascii_case(&udid))
                        .cloned()
                        .ok_or_else(|| AppleError::Tool {
                            tool: "simctl create",
                            message: format!(
                                "{} ({udid}) is not listed after creating it",
                                new.name
                            ),
                        })?
                }
            };
            chosen.push(sim);
        }
        let inner = chosen.pop().expect("two displays");
        let cover = chosen.pop().expect("two displays");
        Ok(DuoSimulators { cover, inner })
    }

    /// Installs and launches the app a build made, sending its output to
    /// `log` until it exits (`Succeeded`) or `cancel` fires or drops
    /// (`Cancelled`; the app is terminated).
    pub async fn launch(
        &self,
        request: LaunchRequest,
        log: LogSender,
        cancel: oneshot::Receiver<()>,
    ) -> BuildOutcome {
        match self {
            #[cfg(target_os = "macos")]
            Xcode::Real => simctl::launch(request, log, cancel).await,
            Xcode::Replay {
                fixture,
                line_delay,
            } => replay::launch(fixture, *line_delay, request, log, cancel).await,
        }
    }
}

/// Whether the developer folder in use holds `xcodebuild`: the one the
/// environment names (an app or the folder in it), else `xcode-select`'s
/// link, else the app in its usual place, which is how `xcrun` looks.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn has_xcodebuild(named: Option<PathBuf>, selected: &Path, usual: &Path) -> bool {
    let inside = |app: &Path| app.join("Contents").join("Developer");
    let dir = match named.filter(|dir| !dir.as_os_str().is_empty()) {
        Some(app) if inside(&app).is_dir() => inside(&app),
        Some(dir) => dir,
        None if selected.exists() => selected.to_owned(),
        None => inside(usual),
    };
    dir.join("usr").join("bin").join("xcodebuild").is_file()
}

/// Picks the scheme to build: the one asked for, the only one, or the one
/// named like the container.
pub fn choose_scheme(
    asked: Option<&str>,
    list: &XcodeList,
    container: &Container,
) -> Result<String, AppleError> {
    if let Some(asked) = asked {
        return if list.schemes.iter().any(|s| s == asked) {
            Ok(asked.to_owned())
        } else {
            Err(AppleError::Choice(format!(
                "no scheme {asked:?} in {}; it has: {}",
                list.container,
                list.schemes.join(", ")
            )))
        };
    }
    match list.schemes.as_slice() {
        [] => Err(AppleError::Choice(format!(
            "{} has no schemes; share one in Xcode (Product › Scheme › Manage Schemes)",
            list.container
        ))),
        [only] => Ok(only.clone()),
        several => several
            .iter()
            .find(|s| **s == container.stem())
            .cloned()
            .ok_or_else(|| {
                AppleError::Choice(format!(
                    "{} has several schemes; pick one with --scheme: {}",
                    list.container,
                    several.join(", ")
                ))
            }),
    }
}

/// Turns the short destination names into `xcodebuild -destination` values.
pub fn expand_destination(asked: &str) -> String {
    match asked.trim().to_ascii_lowercase().as_str() {
        "ios" | "ios-sim" | "ios-simulator" | "simulator" => {
            "generic/platform=iOS Simulator".to_owned()
        }
        "macos" | "mac" => "platform=macOS".to_owned(),
        _ => asked.trim().to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(schemes: &[&str]) -> XcodeList {
        XcodeList {
            container: "App.xcodeproj".into(),
            schemes: schemes.iter().map(|s| (*s).to_owned()).collect(),
            configurations: vec![],
        }
    }

    fn container() -> Container {
        Container {
            kind: ContainerKind::Project,
            name: "App.xcodeproj".into(),
        }
    }

    #[test]
    fn scheme_choice() {
        let c = container();
        assert_eq!(choose_scheme(None, &list(&["Only"]), &c).unwrap(), "Only");
        assert_eq!(
            choose_scheme(None, &list(&["AppTests", "App"]), &c).unwrap(),
            "App"
        );
        assert_eq!(
            choose_scheme(Some("B"), &list(&["A", "B"]), &c).unwrap(),
            "B"
        );
        let several = choose_scheme(None, &list(&["A", "B"]), &c).unwrap_err();
        assert!(several.to_string().contains("--scheme: A, B"), "{several}");
        assert!(choose_scheme(Some("C"), &list(&["A"]), &c).is_err());
        assert!(choose_scheme(None, &list(&[]), &c).is_err());
    }

    #[tokio::test]
    async fn duo_stand_ins_on_a_replayed_node() {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/replay-run");
        let duo = Xcode::replay(fixture, Duration::ZERO)
            .duo_stand_ins()
            .await
            .unwrap();
        // No stand-in type and no runtimes to create one: the smallest
        // iPhone and iPad there are.
        assert_eq!(duo.cover.name, "iPhone 17");
        assert_eq!(duo.inner.name, "iPad Pro 11-inch (M5)");
    }

    #[test]
    fn command_line_tools_alone_are_not_xcode() {
        let tmp = tempfile::tempdir().unwrap();
        let app = tmp.path().join("Xcode.app");
        let developer = app.join("Contents").join("Developer");
        std::fs::create_dir_all(developer.join("usr").join("bin")).unwrap();
        let tools = tmp.path().join("CommandLineTools");
        std::fs::create_dir_all(tools.join("usr").join("bin")).unwrap();
        let none = tmp.path().join("none");
        assert!(!has_xcodebuild(None, &none, &app), "no xcodebuild yet");
        let tool = developer.join("usr").join("bin").join("xcodebuild");
        std::fs::write(tool, "").unwrap();
        assert!(has_xcodebuild(None, &none, &app));
        assert!(has_xcodebuild(None, &developer, &none));
        assert!(!has_xcodebuild(None, &tools, &app), "the link decides");
        assert!(has_xcodebuild(Some(app.clone()), &tools, &none));
        assert!(has_xcodebuild(Some(developer), &tools, &none));
        assert!(!has_xcodebuild(Some(tools), &none, &app));
    }

    #[test]
    fn destination_shorthands() {
        assert_eq!(expand_destination("ios"), "generic/platform=iOS Simulator");
        assert_eq!(expand_destination("macOS"), "platform=macOS");
        assert_eq!(
            expand_destination("platform=iOS Simulator,name=iPhone 17"),
            "platform=iOS Simulator,name=iPhone 17"
        );
    }
}
