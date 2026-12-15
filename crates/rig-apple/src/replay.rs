//! A recorded build played back, standing in for Xcode where there is none.

use std::path::Path;
use std::time::Duration;

use rig_proto::methods::{JobStatus, Simulator, UiAction, UiElement, UiTarget, UiTree, XcodeList};
use tokio::sync::oneshot;

use crate::list::parse_list;
use crate::results::parse_build_results;
use crate::sim::parse_devices;
use crate::{
    AppleError, BuildOutcome, BuildRequest, Container, ImageType, LaunchRequest, LogSender,
    find_container,
};

const ROOT: &str = "@ROOT@";

pub fn list(fixture: &Path, container: &Container) -> Result<XcodeList, AppleError> {
    let text = std::fs::read_to_string(fixture.join("list.json"))?;
    parse_list(&text, container)
}

/// The root as a `file://` URL path: `/` separators, leading `/`.
fn url_path(root: &Path) -> String {
    let path = root.to_string_lossy().replace('\\', "/");
    let path = path.strip_prefix("//?/").unwrap_or(&path);
    if path.starts_with('/') {
        path.to_owned()
    } else {
        format!("/{path}")
    }
}

pub async fn build(
    fixture: &Path,
    line_delay: Duration,
    request: BuildRequest,
    log: LogSender,
    mut cancel: oneshot::Receiver<()>,
) -> BuildOutcome {
    if let Err(e) = find_container(&request.dir) {
        return BuildOutcome::failed(e);
    }
    let read = |name: &str| std::fs::read_to_string(fixture.join(name));
    let (lines, results) = match (read("build.log"), read("build-results.json")) {
        (Ok(lines), Ok(results)) => (lines, results),
        (Err(e), _) | (_, Err(e)) => return BuildOutcome::failed(format!("replay fixture: {e}")),
    };
    let native_root = request.root.to_string_lossy().into_owned();
    for line in lines.lines() {
        if !line_delay.is_zero() {
            tokio::select! {
                _ = tokio::time::sleep(line_delay) => {}
                _ = &mut cancel => return BuildOutcome {
                    status: JobStatus::Cancelled,
                    diagnostics: Vec::new(),
                    error: None,
                },
            }
        }
        let _ = log.send(line.replace(ROOT, &native_root));
    }
    let results = results.replace(ROOT, &url_path(&request.root));
    match parse_build_results(&results, &request.root) {
        Ok(parsed) => BuildOutcome {
            status: if parsed.status.as_deref() == Some("succeeded") {
                JobStatus::Succeeded
            } else {
                JobStatus::Failed
            },
            diagnostics: parsed.diagnostics,
            error: None,
        },
        Err(e) => BuildOutcome::failed(e),
    }
}

pub fn simulators(fixture: &Path) -> Result<Vec<Simulator>, AppleError> {
    parse_devices(&std::fs::read_to_string(fixture.join("sims.json"))?)
}

fn known(fixture: &Path, udid: &str) -> Result<(), AppleError> {
    if simulators(fixture)?.iter().any(|s| s.udid == udid) {
        Ok(())
    } else {
        Err(AppleError::Tool {
            tool: "simctl",
            message: format!("Invalid device: {udid}"),
        })
    }
}

pub fn boot(fixture: &Path, udid: &str) -> Result<(), AppleError> {
    known(fixture, udid)
}

pub fn screenshot(fixture: &Path, udid: &str, kind: ImageType) -> Result<Vec<u8>, AppleError> {
    known(fixture, udid)?;
    let name = match kind {
        ImageType::Png => "screen.png",
        ImageType::Jpeg => "screen.jpg",
    };
    Ok(std::fs::read(fixture.join(name))?)
}

/// The app's screen as recorded in `ui.json`.
pub fn ui_snapshot(fixture: &Path, udid: &str) -> Result<UiTree, AppleError> {
    known(fixture, udid)?;
    let text = std::fs::read_to_string(fixture.join("ui.json"))?;
    serde_json::from_str(&text).map_err(|e| AppleError::Parse {
        tool: "replay ui.json",
        message: e.to_string(),
    })
}

/// The element `target` names, as the helper finds it.
fn find<'a>(tree: &'a UiTree, target: &UiTarget) -> Option<&'a UiElement> {
    let elements = || tree.elements.iter().rev();
    if let Some(r) = &target.reference {
        return tree.elements.iter().find(|e| e.reference == *r);
    }
    if let Some(id) = &target.id {
        return elements().find(|e| e.id == *id);
    }
    if let Some(text) = &target.text {
        let text = text.to_lowercase();
        return elements()
            .find(|e| e.label.to_lowercase() == text || e.value.to_lowercase() == text)
            .or_else(|| elements().find(|e| e.shows(&text)));
    }
    let (mut x, mut y) = (target.x?, target.y?);
    if target.relative {
        x *= tree.screen.width;
        y *= tree.screen.height;
    }
    elements()
        .filter(|e| {
            let f = e.frame;
            x >= f.x && x <= f.x + f.width && y >= f.y && y <= f.y + f.height
        })
        .min_by(|a, b| {
            (a.frame.width * a.frame.height).total_cmp(&(b.frame.width * b.frame.height))
        })
}

/// Acts on the recorded screen: says what the helper would have done.
pub fn ui_act(fixture: &Path, udid: &str, action: &UiAction) -> Result<String, AppleError> {
    let tree = ui_snapshot(fixture, udid)?;
    let named = |target: &UiTarget| {
        find(&tree, target)
            .map(|e| format!("{} {:?}", e.role, e.label))
            .ok_or_else(|| AppleError::Choice(format!("no element {target}")))
    };
    Ok(match action {
        UiAction::Tap { target } => format!("tapped {}", named(target)?),
        UiAction::Fill { target, .. } => format!("filled {}", named(target)?),
        UiAction::Type { text } => format!("typed {} characters", text.chars().count()),
        UiAction::Press { key } => format!("pressed {key}"),
        UiAction::Scroll { direction, .. } => format!("scrolled {direction}"),
    })
}

/// Plays `app.log`, then runs until cancelled, like an app that stays open.
pub async fn launch(
    fixture: &Path,
    line_delay: Duration,
    request: LaunchRequest,
    log: LogSender,
    cancel: oneshot::Receiver<()>,
) -> BuildOutcome {
    if let Err(e) = known(fixture, &request.udid) {
        return BuildOutcome::failed(e);
    }
    let lines = match std::fs::read_to_string(fixture.join("app.log")) {
        Ok(lines) => lines,
        Err(e) => return BuildOutcome::failed(format!("replay fixture: {e}")),
    };
    let _ = log.send(format!(
        "{}com.example.App",
        rig_proto::methods::LAUNCH_MARK
    ));
    for line in lines.lines() {
        tokio::time::sleep(line_delay).await;
        let _ = log.send(line.to_owned());
    }
    // Dropped (not fired) also means stop.
    let _ = cancel.await;
    BuildOutcome {
        status: JobStatus::Cancelled,
        diagnostics: Vec::new(),
        error: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rig_proto::methods::{BuildOptions, Severity};

    fn fixture() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/replay-app")
    }

    fn project() -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("ios/App.xcodeproj")).unwrap();
        tmp
    }

    fn request(root: &Path) -> BuildRequest {
        BuildRequest {
            root: root.to_owned(),
            dir: root.join("ios"),
            work: root.join("work"),
            options: BuildOptions::default(),
        }
    }

    #[tokio::test]
    async fn replays_log_and_maps_diagnostics() {
        let tmp = project();
        let (log, mut lines) = tokio::sync::mpsc::unbounded_channel();
        let (_keep, cancel) = oneshot::channel();
        let xcode = crate::Xcode::replay(fixture(), Duration::ZERO);
        let outcome = xcode.build(request(tmp.path()), log, cancel).await;
        assert_eq!(outcome.status, JobStatus::Failed);
        let error = &outcome.diagnostics[0];
        assert_eq!(error.severity, Severity::Error);
        assert_eq!(error.file.as_deref(), Some("ios/Sources/App/View.swift"));
        assert_eq!((error.line, error.column), (Some(12), Some(5)));
        let mut all = String::new();
        while let Ok(line) = lines.try_recv() {
            all.push_str(&line);
            all.push('\n');
        }
        assert!(all.contains("** BUILD FAILED **"), "{all}");
        assert!(!all.contains(ROOT));
        let listed = xcode.list(&tmp.path().join("ios")).await.unwrap();
        assert_eq!(listed.schemes, ["App"]);
    }

    #[tokio::test]
    async fn cancel_stops_it() {
        let tmp = project();
        let (log, _lines) = tokio::sync::mpsc::unbounded_channel();
        let (stop, cancel) = oneshot::channel();
        let xcode = crate::Xcode::replay(fixture(), Duration::from_millis(50));
        let build =
            tokio::spawn(async move { xcode.build(request(tmp.path()), log, cancel).await });
        tokio::time::sleep(Duration::from_millis(80)).await;
        stop.send(()).unwrap();
        assert_eq!(build.await.unwrap().status, JobStatus::Cancelled);
    }

    #[tokio::test]
    async fn no_project_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let (log, _lines) = tokio::sync::mpsc::unbounded_channel();
        let (_keep, cancel) = oneshot::channel();
        let xcode = crate::Xcode::replay(fixture(), Duration::ZERO);
        let outcome = xcode.build(request(tmp.path()), log, cancel).await;
        assert_eq!(outcome.status, JobStatus::Failed);
        assert!(outcome.error.unwrap().contains("no .xcworkspace"));
    }

    #[test]
    fn replayed_actions_find_elements_as_the_helper_does() {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/replay-run");
        const UDID: &str = "9F1D2A33-0000-4000-8000-000000000171";
        let tree = ui_snapshot(&fixture, UDID).unwrap();
        assert_eq!(tree.elements.len(), 3);
        let at = |target: UiTarget| find(&tree, &target).map(|e| e.reference.clone());
        assert_eq!(at(UiTarget::by_ref("e2")).as_deref(), Some("e2"));
        assert_eq!(at(UiTarget::by_text("tapped 0")).as_deref(), Some("e2"));
        assert_eq!(at(UiTarget::by_text("Hello, rig!")).as_deref(), Some("e1"));
        let id = UiTarget {
            id: Some("name".into()),
            ..UiTarget::default()
        };
        assert_eq!(at(id).as_deref(), Some("e3"));
        // The middle of the screen, as a click on the preview sends it.
        let click = UiTarget {
            x: Some(0.5),
            y: Some(467.0 / 852.0),
            relative: true,
            ..UiTarget::default()
        };
        assert_eq!(at(click).as_deref(), Some("e2"));
        assert_eq!(at(UiTarget::by_text("Nope")), None);

        let tap = UiAction::Tap {
            target: UiTarget::by_text("Tapped 0 times"),
        };
        assert_eq!(
            ui_act(&fixture, UDID, &tap).unwrap(),
            "tapped button \"Tapped 0 times\""
        );
        let missing = UiAction::Tap {
            target: UiTarget::by_text("Nope"),
        };
        assert!(ui_act(&fixture, UDID, &missing).is_err());
    }
}
