//! The user's own Xcode: `xcodebuild` and `xcrun xcresulttool`.

use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use rig_proto::methods::{JobStatus, Severity, XcodeList};
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot};

use crate::list::parse_list;
use crate::results::{parse_build_results, tool_error};
use crate::{
    AppleError, BuildOutcome, BuildRequest, Container, LogSender, choose_scheme, destinations,
    expand_destination, find_container,
};

/// How long `xcodebuild` gets to stop after SIGTERM before it is killed.
const STOP_GRACE: Duration = Duration::from_secs(10);

const RESULT_BUNDLE: &str = "result.xcresult";
pub(crate) const DERIVED_DATA: &str = "DerivedData";

fn xcodebuild(dir: &Path, container: &Container) -> Command {
    let mut command = Command::new("xcodebuild");
    command
        .args(container.args())
        .current_dir(dir)
        .stdin(Stdio::null())
        .kill_on_drop(true);
    command
}

/// Runs a short command and returns its stdout.
pub(crate) async fn output(mut command: Command, tool: &'static str) -> Result<String, AppleError> {
    let out = command
        .output()
        .await
        .map_err(|source| AppleError::Spawn { tool, source })?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let message = stderr
            .lines()
            .rfind(|l| !l.trim().is_empty())
            .unwrap_or("no output")
            .trim()
            .to_owned();
        return Err(AppleError::Tool { tool, message });
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub async fn list(dir: &Path, container: &Container) -> Result<XcodeList, AppleError> {
    let mut command = xcodebuild(dir, container);
    command.args(["-list", "-json"]);
    parse_list(&output(command, "xcodebuild -list").await?, container)
}

async fn default_destination(
    dir: &Path,
    container: &Container,
    scheme: &str,
) -> Result<String, AppleError> {
    let mut command = xcodebuild(dir, container);
    command.args(["-showdestinations", "-scheme", scheme]);
    let text = output(command, "xcodebuild -showdestinations").await?;
    destinations::choose(&destinations::parse_available(&text)).ok_or_else(|| {
        AppleError::Choice(format!(
            "scheme {scheme} has no destination this Mac can build for; install a platform \
             in Xcode › Settings › Components"
        ))
    })
}

/// What to pass to `xcodebuild`, after filling in defaults.
struct Plan {
    container: Container,
    scheme: String,
    destination: String,
    configuration: String,
}

async fn plan(request: &BuildRequest, log: &LogSender) -> Result<Plan, AppleError> {
    let container = find_container(&request.dir)?;
    let options = &request.options;
    let scheme = match &options.scheme {
        // Trust the name: listing takes seconds, and xcodebuild says so if
        // the scheme is wrong.
        Some(scheme) => scheme.clone(),
        None => {
            let _ = log.send(format!("rig: listing the schemes in {}", container.name));
            let listed = list(&request.dir, &container).await?;
            choose_scheme(None, &listed, &container)?
        }
    };
    let destination = match &options.destination {
        Some(asked) => expand_destination(asked),
        None => {
            let _ = log.send(format!("rig: choosing a destination for {scheme}"));
            default_destination(&request.dir, &container, &scheme).await?
        }
    };
    Ok(Plan {
        container,
        scheme,
        destination,
        configuration: options
            .configuration
            .clone()
            .unwrap_or_else(|| "Debug".to_owned()),
    })
}

fn cancelled() -> BuildOutcome {
    BuildOutcome {
        status: JobStatus::Cancelled,
        diagnostics: Vec::new(),
        error: None,
    }
}

pub async fn build(
    request: BuildRequest,
    log: LogSender,
    mut cancel: oneshot::Receiver<()>,
) -> BuildOutcome {
    let plan = tokio::select! {
        plan = plan(&request, &log) => match plan {
            Ok(plan) => plan,
            Err(e) => return BuildOutcome::failed(e),
        },
        _ = &mut cancel => return cancelled(),
    };
    let _ = log.send(format!(
        "rig: building {} ({}) for {}",
        plan.scheme, plan.configuration, plan.destination
    ));

    let bundle = request.work.join(RESULT_BUNDLE);
    if let Err(e) = std::fs::create_dir_all(&request.work) {
        return BuildOutcome::failed(format!("cannot create {}: {e}", request.work.display()));
    }
    // xcodebuild refuses to overwrite a result bundle.
    match std::fs::remove_dir_all(&bundle) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            return BuildOutcome::failed(format!("cannot remove {}: {e}", bundle.display()));
        }
        _ => {}
    }

    let mut command = xcodebuild(&request.dir, &plan.container);
    command
        .args(["-scheme", &plan.scheme])
        .args(["-configuration", &plan.configuration])
        .args(["-destination", &plan.destination])
        .arg("-derivedDataPath")
        .arg(request.work.join(DERIVED_DATA))
        .arg("-resultBundlePath")
        .arg(&bundle)
        .args(["-hideShellScriptEnvironment", "build"])
        // Line by line, not in 4 KB blocks.
        .env("NSUnbufferedIO", "YES")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => return BuildOutcome::failed(format!("cannot run xcodebuild: {e}")),
    };

    let (line_tx, mut lines) = mpsc::unbounded_channel();
    let readers = [
        child.stdout.take().map(|s| read_lines(s, line_tx.clone())),
        child.stderr.take().map(|s| read_lines(s, line_tx.clone())),
    ];
    drop(line_tx);

    let mut tool_errors = Vec::new();
    let mut forward = |line: String| {
        if let Some(d) = tool_error(&line) {
            tool_errors.push(d);
        }
        let _ = log.send(line);
    };
    let mut status: Option<std::io::Result<ExitStatus>> = None;
    let mut was_cancelled = false;
    let mut lines_open = true;
    while status.is_none() || lines_open {
        tokio::select! {
            line = lines.recv(), if lines_open => match line {
                Some(line) => forward(line),
                None => lines_open = false,
            },
            exit = child.wait(), if status.is_none() => status = Some(exit),
            _ = &mut cancel, if !was_cancelled && status.is_none() => {
                was_cancelled = true;
                let _ = log.send("rig: stopping xcodebuild".to_owned());
                stop(&mut child).await;
            }
        }
    }
    for reader in readers.into_iter().flatten() {
        let _ = reader.await;
    }
    if was_cancelled {
        return cancelled();
    }
    let exit = match status {
        Some(Ok(exit)) => exit,
        Some(Err(e)) => return BuildOutcome::failed(format!("waiting for xcodebuild: {e}")),
        None => unreachable!("the loop runs until the process exits"),
    };

    let mut diagnostics = match read_results(&bundle, &request.root).await {
        Ok(diagnostics) => diagnostics,
        Err(e) => {
            if bundle.exists() {
                let _ = log.send(format!("rig: cannot read the result bundle: {e}"));
            }
            Vec::new()
        }
    };
    if !diagnostics.iter().any(|d| d.severity == Severity::Error) {
        diagnostics.extend(tool_errors);
    }
    let succeeded = exit.success();
    let error = (!succeeded && !diagnostics.iter().any(|d| d.severity == Severity::Error))
        .then(|| format!("xcodebuild failed ({exit})"));
    BuildOutcome {
        status: if succeeded {
            JobStatus::Succeeded
        } else {
            JobStatus::Failed
        },
        diagnostics,
        error,
    }
}

pub(crate) fn read_lines(
    stream: impl AsyncRead + Unpin + Send + 'static,
    out: mpsc::UnboundedSender<String>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut reader = BufReader::new(stream);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match reader.read_until(b'\n', &mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let line = String::from_utf8_lossy(&buf);
                    let line = line.trim_end_matches(['\n', '\r']).to_owned();
                    if out.send(line).is_err() {
                        break;
                    }
                }
            }
        }
    })
}

/// SIGTERM lets xcodebuild stop its compilers; SIGKILL if it lingers.
pub(crate) async fn stop(child: &mut tokio::process::Child) {
    if let Some(pid) = child.id() {
        let _ = Command::new("kill")
            .args(["-TERM", &pid.to_string()])
            .status()
            .await;
        if tokio::time::timeout(STOP_GRACE, child.wait()).await.is_ok() {
            return;
        }
    }
    let _ = child.kill().await;
}

async fn read_results(
    bundle: &Path,
    root: &Path,
) -> Result<Vec<rig_proto::methods::Diagnostic>, AppleError> {
    let mut command = Command::new("xcrun");
    command
        .args(["xcresulttool", "get", "build-results", "--path"])
        .arg(bundle)
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let text = output(command, "xcresulttool").await?;
    Ok(parse_build_results(&text, root)?.diagnostics)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use rig_proto::methods::BuildOptions;

    /// Builds examples/HelloRig with the real Xcode, then again with a
    /// planted error. Slow; CI runs it on macOS with `--ignored`.
    #[tokio::test]
    #[ignore = "needs Xcode; slow"]
    async fn builds_hellorig_and_finds_a_planted_error() {
        let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/HelloRig");
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("tree");
        copy_dir(&example, &root);
        let request = BuildRequest {
            root: root.clone(),
            dir: root.clone(),
            work: tmp.path().join("work"),
            options: BuildOptions {
                destination: Some("macos".into()),
                ..BuildOptions::default()
            },
        };

        let run = |request: BuildRequest| async move {
            let (log, mut lines) = mpsc::unbounded_channel();
            let (_keep, cancel) = oneshot::channel();
            let outcome = build(request, log, cancel).await;
            let mut text = String::new();
            while let Ok(line) = lines.try_recv() {
                text.push_str(&line);
                text.push('\n');
            }
            (outcome, text)
        };

        let (ok, text) = run(request.clone()).await;
        assert_eq!(ok.status, JobStatus::Succeeded, "{ok:?}\n{text}");
        assert!(text.contains("BUILD SUCCEEDED"), "{text}");

        let view = root.join("HelloRig/ContentView.swift");
        let source = std::fs::read_to_string(&view).unwrap();
        let planted = source.replacen(
            "Text(\"Hello, rig!\")",
            "Text(\"Hello, rig!\" + missingName)",
            1,
        );
        assert_ne!(source, planted, "the planted line moved");
        std::fs::write(&view, planted).unwrap();
        let (bad, text) = run(request).await;
        assert_eq!(bad.status, JobStatus::Failed, "{text}");
        let error = bad
            .diagnostics
            .iter()
            .find(|d| d.severity == Severity::Error)
            .unwrap_or_else(|| panic!("{bad:?}"));
        assert_eq!(error.file.as_deref(), Some("HelloRig/ContentView.swift"));
        assert_eq!(error.line, Some(8));
        assert!(error.message.contains("missingName"), "{error:?}");
    }

    pub(crate) fn copy_dir(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let target = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_dir(&entry.path(), &target);
            } else {
                std::fs::copy(entry.path(), target).unwrap();
            }
        }
    }
}
