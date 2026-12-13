//! `rig build`: sync to the node, build there, stream the log here.

use std::path::Path;

use anyhow::{Context, bail};
use rig_core::client::Client;
use rig_proto::methods::{
    BuildCancel, BuildOptions, BuildStart, BuildStartParams, Diagnostic, JobDiagnostic, JobDone,
    JobIdParams, JobLog, JobStatus, NotificationMethod, Severity,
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

    let mut diagnostics = Vec::new();
    let mut cancelling = false;
    let done = loop {
        tokio::select! {
            note = notes.recv() => {
                let Some(note) = note else { bail!("rigd closed the connection") };
                if let Some(done) = handle(&job.id, note, &mut diagnostics) {
                    break done;
                }
            }
            _ = tokio::signal::ctrl_c(), if !cancelling => {
                cancelling = true;
                eprintln!("Cancelling the build (Ctrl-C again to leave it running)...");
                client.call::<BuildCancel>(JobIdParams { job_id: job.id.clone() }).await?;
            }
        }
    };

    let cwd = std::env::current_dir().ok();
    if !diagnostics.is_empty() {
        println!();
    }
    for d in &diagnostics {
        println!("{}", format_diagnostic(d, cwd.as_deref()));
    }
    let summary = format!(
        "{} in {:.1} s ({}, {})",
        match done.status {
            JobStatus::Succeeded => "Build succeeded",
            JobStatus::Failed => "Build failed",
            JobStatus::Cancelled => "Build cancelled",
            JobStatus::Running => "Build ended",
        },
        done.duration_ms as f64 / 1000.0,
        count(done.errors, "error"),
        count(done.warnings, "warning"),
    );
    eprintln!("{summary}");
    if let Some(error) = &done.error {
        eprintln!("  {error}");
    }
    match done.status {
        JobStatus::Succeeded => Ok(()),
        _ => std::process::exit(1),
    }
}

fn handle(
    id: &str,
    note: Notification,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<rig_proto::methods::JobDoneParams> {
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

/// `path:line:col: error: message`, the form editors and terminals link.
/// The path is relative to `cwd` when the file is under it.
pub fn format_diagnostic(d: &Diagnostic, cwd: Option<&Path>) -> String {
    let file = match (&d.path, cwd) {
        (Some(path), Some(cwd)) => Path::new(path)
            .strip_prefix(cwd)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| path.clone()),
        (Some(path), None) => path.clone(),
        (None, _) => d.file.clone().unwrap_or_default(),
    };
    let mut location = file;
    for n in [d.line, d.column].into_iter().flatten() {
        location.push_str(&format!(":{n}"));
    }
    let severity = match d.severity {
        Severity::Error => "error",
        Severity::Warning => "warning",
    };
    if location.is_empty() {
        format!("{severity}: {}", d.message)
    } else {
        format!("{location}: {severity}: {}", d.message)
    }
}

fn count(n: u32, noun: &str) -> String {
    if n == 1 {
        format!("1 {noun}")
    } else {
        format!("{n} {noun}s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diagnostic(path: Option<&Path>) -> Diagnostic {
        Diagnostic {
            severity: Severity::Error,
            message: "cannot find 'titel' in scope".into(),
            file: Some("Sources/App/View.swift".into()),
            path: path.map(|p| p.to_string_lossy().into_owned()),
            line: Some(12),
            column: Some(5),
            category: None,
        }
    }

    #[test]
    fn diagnostics_read_like_compiler_output() {
        let root = std::env::temp_dir().join("app");
        let file = root.join("Sources").join("App").join("View.swift");
        let d = diagnostic(Some(&file));
        let rel = Path::new("Sources").join("App").join("View.swift");
        assert_eq!(
            format_diagnostic(&d, Some(&root)),
            format!(
                "{}:12:5: error: cannot find 'titel' in scope",
                rel.display()
            )
        );
        assert_eq!(
            format_diagnostic(&diagnostic(None), None),
            "Sources/App/View.swift:12:5: error: cannot find 'titel' in scope"
        );
        let bare = Diagnostic {
            file: None,
            line: None,
            column: None,
            severity: Severity::Warning,
            ..diagnostic(None)
        };
        assert_eq!(
            format_diagnostic(&bare, None),
            "warning: cannot find 'titel' in scope"
        );
    }
}
