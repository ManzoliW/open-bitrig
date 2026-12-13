//! `rig build`: sync to the node, build there, stream the log here.

use std::path::Path;

use anyhow::{Context, bail};
use rig_core::client::Client;
use rig_core::diagnostics::{count, format_diagnostic};
use rig_proto::methods::{
    BuildCancel, BuildOptions, BuildStart, BuildStartParams, Diagnostic, JobDiagnostic, JobDone,
    JobDoneParams, JobIdParams, JobInfo, JobLog, JobStatus, NotificationMethod, RunStop,
};
use rig_proto::rpc::Notification;
use std::io::Write;

pub async fn build(
    client: &Client,
    path: &Path,
    node: Option<String>,
    options: BuildOptions,
) -> anyhow::Result<()> {
    let mut notes = client
        .take_notifications()
        .context("notifications already taken")?;
    let path =
        std::path::absolute(path).with_context(|| format!("cannot resolve {}", path.display()))?;
    let job = client
        .call::<BuildStart>(BuildStartParams {
            path: path.to_string_lossy().into_owned(),
            node,
            build: options,
        })
        .await?;
    eprintln!("Building {} on {} (job {})", job.title, job.node, job.id);
    let followed = follow(client, &mut notes, &job, None).await?;
    let done = followed
        .done
        .expect("follow waits for job.done without a detach mark");
    report(&followed.diagnostics, &done, "Build");
    match done.status {
        JobStatus::Succeeded => Ok(()),
        _ => std::process::exit(1),
    }
}

/// What a followed job said.
pub struct Followed {
    pub diagnostics: Vec<Diagnostic>,
    /// `None` when following stopped at the detach mark.
    pub done: Option<JobDoneParams>,
}

/// After the launch line, how long `--detach` waits for the app's first
/// output, and then for more of it: the app has drawn by then, so a
/// `rig shot` right after shows it (as the MCP `run` tool does).
const FIRST_OUTPUT: std::time::Duration = std::time::Duration::from_secs(20);
const MORE_OUTPUT: std::time::Duration = std::time::Duration::from_secs(1);

/// Where `--detach` is: before the launch line, or after it and how many
/// batches of the app's own output came since.
#[derive(Default)]
struct Detach {
    launched: bool,
    output: usize,
}

/// Prints a job's log as it comes until `job.done`, or, given `detach_at`,
/// until the app has printed something after a line starting with it (or
/// [`FIRST_OUTPUT`] passed). Ctrl-C cancels the job (once).
pub async fn follow(
    client: &Client,
    notes: &mut tokio::sync::mpsc::UnboundedReceiver<Notification>,
    job: &JobInfo,
    detach_at: Option<&str>,
) -> anyhow::Result<Followed> {
    let mut diagnostics = Vec::new();
    let mut cancelling = false;
    let mut detach = Detach::default();
    let mut deadline: Option<tokio::time::Instant> = None;
    let mut first_deadline = None;
    let done = loop {
        let wait = async {
            match deadline {
                Some(at) => tokio::time::sleep_until(at).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            note = notes.recv() => {
                let Some(note) = note else { bail!("rigd closed the connection") };
                let (launched, output) = (detach.launched, detach.output);
                if let Some(done) = handle(&job.id, note, &mut diagnostics, detach_at, &mut detach) {
                    break Some(done);
                }
                let now = tokio::time::Instant::now();
                if detach.launched && !launched {
                    first_deadline = Some(now + FIRST_OUTPUT);
                    deadline = first_deadline;
                }
                if detach.output > output {
                    deadline = first_deadline.map(|first| (now + MORE_OUTPUT).min(first));
                }
            }
            () = wait => break None,
            _ = tokio::signal::ctrl_c(), if !cancelling => {
                cancelling = true;
                if job.kind == "run" {
                    eprintln!("Stopping the app (Ctrl-C again to leave it running)...");
                    client.call::<RunStop>(JobIdParams { job_id: job.id.clone() }).await?;
                } else {
                    eprintln!("Cancelling the build (Ctrl-C again to leave it running)...");
                    client.call::<BuildCancel>(JobIdParams { job_id: job.id.clone() }).await?;
                }
            }
        }
    };
    Ok(Followed { diagnostics, done })
}

/// Prints the diagnostics and a summary line such as `Build failed in
/// 3.2 s (1 error, 0 warnings)`.
pub fn report(diagnostics: &[Diagnostic], done: &JobDoneParams, what: &str) {
    let cwd = std::env::current_dir().ok();
    if !diagnostics.is_empty() {
        println!();
    }
    for d in diagnostics {
        println!("{}", format_diagnostic(d, cwd.as_deref()));
    }
    let outcome = match (what, done.status) {
        ("Run", JobStatus::Succeeded) => "Run ended: the app exited",
        ("Run", JobStatus::Cancelled) => "Run stopped",
        (_, JobStatus::Succeeded) => "succeeded",
        (_, JobStatus::Failed) => "failed",
        (_, JobStatus::Cancelled) => "cancelled",
        (_, JobStatus::Running) => "ended",
    };
    let outcome = if outcome.starts_with("Run ") {
        outcome.to_owned()
    } else {
        format!("{what} {outcome}")
    };
    let after = if what == "Run" { "after" } else { "in" };
    eprintln!(
        "{outcome} {after} {:.1} s ({}, {})",
        done.duration_ms as f64 / 1000.0,
        count(done.errors, "error"),
        count(done.warnings, "warning"),
    );
    if let Some(error) = &done.error {
        eprintln!("  {error}");
    }
}

fn handle(
    id: &str,
    note: Notification,
    diagnostics: &mut Vec<Diagnostic>,
    detach_at: Option<&str>,
    detach: &mut Detach,
) -> Option<JobDoneParams> {
    let for_us = note.params.get("job_id").and_then(|v| v.as_str()) == Some(id);
    if !for_us {
        return None;
    }
    match note.method.as_str() {
        JobLog::NAME => {
            if let Ok(p) =
                serde_json::from_value::<<JobLog as NotificationMethod>::Params>(note.params)
            {
                let mut out = std::io::stdout().lock();
                let _ = out.write_all(p.text.as_bytes());
                let _ = out.flush();
                if let Some(mark) = detach_at {
                    let mut output = false;
                    for line in p.text.lines() {
                        if detach.launched {
                            output = true;
                        } else if line.starts_with(mark) {
                            detach.launched = true;
                        }
                    }
                    detach.output += usize::from(output);
                }
            }
        }
        JobDiagnostic::NAME => {
            if let Ok(p) =
                serde_json::from_value::<<JobDiagnostic as NotificationMethod>::Params>(note.params)
            {
                diagnostics.push(p.diagnostic);
            }
        }
        JobDone::NAME => {
            return serde_json::from_value::<<JobDone as NotificationMethod>::Params>(note.params)
                .ok();
        }
        _ => {}
    }
    None
}
