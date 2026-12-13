//! `rig run`, `rig stop`, `rig shot`, `rig sim` and `rig logs`.

use std::io::Write;
use std::path::Path;

use anyhow::{Context, bail};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use rig_core::client::Client;
use rig_proto::methods::{
    BuildCancel, BuildOptions, JobGet, JobIdParams, JobList, JobStatus, NodeParams, RunStart,
    RunStartParams, RunStop, SimBoot, SimList, SimParams, SimScreenshot, Simulator,
};

use crate::build::{follow, report};

/// The log line a node writes just before launching the app.
const LAUNCHING: &str = "rig: launching ";

pub struct RunOptions {
    pub node: Option<String>,
    pub simulator: Option<String>,
    pub build: BuildOptions,
    /// Return once the app is launching, leaving it running.
    pub detach: bool,
}

pub async fn run(client: &Client, path: &Path, options: RunOptions) -> anyhow::Result<()> {
    let mut notes = client
        .take_notifications()
        .context("notifications already taken")?;
    let path =
        std::path::absolute(path).with_context(|| format!("cannot resolve {}", path.display()))?;
    let job = client
        .call::<RunStart>(RunStartParams {
            path: path.to_string_lossy().into_owned(),
            node: options.node,
            simulator: options.simulator,
            build: options.build,
        })
        .await?;
    eprintln!("Running {} on {} (job {})", job.title, job.node, job.id);
    let detach_at = options.detach.then_some(LAUNCHING);
    let followed = follow(client, &mut notes, &job, detach_at).await?;
    let Some(done) = followed.done else {
        eprintln!(
            "The app is running. `rig shot` saves its screen, `rig logs {} -f` follows it.",
            job.id
        );
        return Ok(());
    };
    report(&followed.diagnostics, &done, "Run");
    match done.status {
        JobStatus::Failed => std::process::exit(1),
        _ => Ok(()),
    }
}

pub async fn shot(
    client: &Client,
    output: &Path,
    node: Option<String>,
    simulator: Option<String>,
) -> anyhow::Result<()> {
    let shot = client
        .call::<SimScreenshot>(SimParams { node, simulator })
        .await?;
    let png = BASE64
        .decode(&shot.png)
        .context("the screenshot is not base64")?;
    std::fs::write(output, &png).with_context(|| format!("cannot write {}", output.display()))?;
    eprintln!(
        "Saved {} ({}, {} KB)",
        output.display(),
        shot.simulator.name,
        png.len().div_ceil(1024)
    );
    Ok(())
}

pub fn format_simulators(sims: &[Simulator]) -> String {
    if sims.is_empty() {
        return "No iOS simulators; install the iOS platform in Xcode › Settings › Components.\n"
            .to_owned();
    }
    let width = sims.iter().map(|s| s.name.len()).max().unwrap_or(0);
    let mut out = String::new();
    for s in sims {
        out.push_str(&format!(
            "{:width$}  {:9}  {:8}  {}\n",
            s.name, s.runtime, s.state, s.udid
        ));
    }
    out
}

pub async fn sim_list(client: &Client, node: Option<String>) -> anyhow::Result<()> {
    let sims = client.call::<SimList>(NodeParams { node }).await?;
    print!("{}", format_simulators(&sims));
    Ok(())
}

pub async fn sim_boot(
    client: &Client,
    node: Option<String>,
    simulator: Option<String>,
) -> anyhow::Result<()> {
    eprintln!("Booting...");
    let sim = client
        .call::<SimBoot>(SimParams { node, simulator })
        .await?;
    eprintln!("{} ({}) is booted", sim.name, sim.runtime);
    Ok(())
}

/// Prints a job's log (the newest job by default); with `follow`, keeps
/// printing until it ends.
pub async fn logs(client: &Client, job: Option<String>, follow_it: bool) -> anyhow::Result<()> {
    let mut notes = client
        .take_notifications()
        .context("notifications already taken")?;
    let id = match job {
        Some(id) => id,
        None => match client.call::<JobList>(()).await?.first() {
            Some(job) => job.id.clone(),
            None => bail!("no jobs yet; start one with `rig build` or `rig run`"),
        },
    };
    let detail = client
        .call::<JobGet>(JobIdParams { job_id: id.clone() })
        .await?;
    // What arrived before the answer is already in its log.
    while notes.try_recv().is_ok() {}
    let mut out = std::io::stdout().lock();
    out.write_all(detail.log.as_bytes())?;
    out.flush()?;
    drop(out);
    if !follow_it || detail.info.status.is_finished() {
        return Ok(());
    }
    let followed = follow(client, &mut notes, &detail.info, None).await?;
    if let Some(done) = followed.done {
        let what = if detail.info.kind == "run" {
            "Run"
        } else {
            "Build"
        };
        report(&followed.diagnostics, &done, what);
    }
    Ok(())
}

/// `rig stop`: stops a run (the app on its simulator) or cancels a build;
/// by default the newest one still going.
pub async fn stop(client: &Client, job: Option<String>) -> anyhow::Result<()> {
    let jobs = client.call::<JobList>(()).await?;
    let job = match job {
        Some(id) => jobs
            .into_iter()
            .find(|job| job.id == id)
            .with_context(|| format!("no job {id}; `rig logs` shows the newest"))?,
        None => jobs
            .into_iter()
            .find(|job| !job.status.is_finished())
            .context("no build or run is going")?,
    };
    if job.status.is_finished() {
        bail!("job {} has already ended", job.id);
    }
    let params = JobIdParams {
        job_id: job.id.clone(),
    };
    if job.kind == "run" {
        client.call::<RunStop>(params).await?;
        println!("Stopping run {} ({})", job.id, job.title);
    } else {
        client.call::<BuildCancel>(params).await?;
        println!("Cancelling build {} ({})", job.id, job.title);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simulators_line_up() {
        let sims = [
            Simulator {
                udid: "A".into(),
                name: "iPhone 17 Pro".into(),
                runtime: "iOS 26.2".into(),
                state: "Booted".into(),
            },
            Simulator {
                udid: "B".into(),
                name: "iPhone 16".into(),
                runtime: "iOS 18.6".into(),
                state: "Shutdown".into(),
            },
        ];
        assert_eq!(
            format_simulators(&sims),
            "iPhone 17 Pro  iOS 26.2   Booted    A\niPhone 16      iOS 18.6   Shutdown  B\n"
        );
        assert!(format_simulators(&[]).contains("Components"));
    }
}
