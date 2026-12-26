//! `rig snapshot`, `rig tap`, `rig fill`, `rig type`, `rig press`,
//! `rig scroll` and `rig wait`: read and drive the running app's screen
//! through its accessibility elements (iOS simulators, see
//! docs/decisions/014-sim-input.md; Android emulators and devices, see
//! docs/decisions/020-android-ui-control.md).

use anyhow::{Context, bail};
use clap::Args;
use rig_core::client::Client;
use rig_proto::methods::{
    JobList, SimAct, SimActParams, SimParams, SimSnapshot, SimWait, SimWaitParams, UiAction,
    UiTarget,
};

/// Which app: the flags every screen command takes.
#[derive(Debug, Clone, Default, Args)]
pub struct Which {
    /// Simulator or Android device: name or id [default: the one the
    /// running run uses, else the booted one].
    #[arg(long, conflicts_with = "display")]
    pub simulator: Option<String>,
    /// For an emulated iPhone Duo run (`rig run --duo`): `cover` (folded)
    /// or `inner` (unfolded) [default: cover].
    #[arg(long, value_parser = ["cover", "inner"])]
    pub display: Option<String>,
    /// Machine, this one's name included [default: the run's, else the
    /// only one that has it].
    #[arg(long)]
    pub node: Option<String>,
}

/// An element: a ref from `rig snapshot` (`e4`) or text it shows, or
/// `--id`, or `--at`.
#[derive(Debug, Clone, Default, Args)]
pub struct Target {
    /// A ref from `rig snapshot` (such as `e4`), or text the element shows
    /// (its whole label first, then part of it; case ignored).
    pub element: Option<String>,
    /// The element's accessibility identifier; on Android, its resource id
    /// (`save` for `R.id.save`).
    #[arg(long, conflicts_with_all = ["element", "at"])]
    pub id: Option<String>,
    /// A point on the screen, in points (Android: pixels) from the top
    /// left: `X,Y`.
    #[arg(long, value_name = "X,Y", conflicts_with = "element")]
    pub at: Option<String>,
}

impl Target {
    /// `None` when nothing was given.
    pub fn resolve(self) -> anyhow::Result<Option<UiTarget>> {
        if let Some(id) = self.id {
            return Ok(Some(UiTarget {
                id: Some(id),
                ..UiTarget::default()
            }));
        }
        if let Some(at) = self.at {
            let (x, y) = parse_point(&at)?;
            return Ok(Some(UiTarget {
                x: Some(x),
                y: Some(y),
                ..UiTarget::default()
            }));
        }
        Ok(self.element.map(|e| UiTarget::parse(&e)))
    }

    fn required(self) -> anyhow::Result<UiTarget> {
        self.resolve()?
            .context("say which element: a ref from `rig snapshot`, its text, --id or --at X,Y")
    }
}

fn parse_point(at: &str) -> anyhow::Result<(f64, f64)> {
    let (x, y) = at
        .split_once(',')
        .with_context(|| format!("--at takes X,Y (such as 120,300), not {at:?}"))?;
    let number = |s: &str| {
        s.trim()
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .with_context(|| format!("--at takes numbers, not {s:?}"))
    };
    Ok((number(x)?, number(y)?))
}

impl Which {
    /// The simulator to ask for: the one named, or the Duo display's;
    /// `None` leaves it to rigd (the run's, else the booted one).
    pub async fn simulator(&self, client: &Client) -> anyhow::Result<Option<String>> {
        if let Some(simulator) = &self.simulator {
            return Ok(Some(simulator.clone()));
        }
        let Some(display) = &self.display else {
            return Ok(None);
        };
        let jobs = client.call::<JobList>(()).await?;
        let duo = jobs
            .iter()
            .filter(|job| !job.status.is_finished())
            .filter(|job| self.node.as_ref().is_none_or(|node| *node == job.node))
            .find_map(|job| job.duo.as_ref())
            .context(
                "--display is for an emulated iPhone Duo run; start one with `rig run --duo`",
            )?;
        let sim = duo
            .display(display)
            .with_context(|| format!("no display {display:?}; use cover or inner"))?;
        Ok(Some(sim.udid.clone()))
    }
}

pub async fn snapshot(client: &Client, which: Which, json: bool) -> anyhow::Result<()> {
    let simulator = which.simulator(client).await?;
    let shot = client
        .call::<SimSnapshot>(SimParams {
            node: which.node,
            simulator,
        })
        .await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&shot.tree)?);
    } else {
        eprintln!("{} ({})", shot.simulator.name, shot.tree.app);
        println!("{}", shot.tree);
    }
    Ok(())
}

pub async fn act(client: &Client, which: Which, action: UiAction) -> anyhow::Result<()> {
    let simulator = which.simulator(client).await?;
    let acted = client
        .call::<SimAct>(SimActParams {
            node: which.node,
            simulator,
            action,
        })
        .await?;
    println!("{}", acted.done);
    Ok(())
}

pub async fn tap(client: &Client, which: Which, target: Target) -> anyhow::Result<()> {
    let target = target.required()?;
    act(client, which, UiAction::Tap { target }).await
}

pub async fn fill(
    client: &Client,
    which: Which,
    target: Target,
    text: String,
) -> anyhow::Result<()> {
    let target = target.required()?;
    act(client, which, UiAction::Fill { target, text }).await
}

pub async fn scroll(
    client: &Client,
    which: Which,
    direction: String,
    target: Target,
) -> anyhow::Result<()> {
    let target = target.resolve()?;
    act(client, which, UiAction::Scroll { target, direction }).await
}

pub async fn wait(
    client: &Client,
    which: Which,
    text: String,
    gone: bool,
    timeout_s: f64,
) -> anyhow::Result<()> {
    if !(timeout_s.is_finite() && timeout_s > 0.0) {
        bail!("--timeout takes seconds, more than 0");
    }
    let simulator = which.simulator(client).await?;
    let shot = client
        .call::<SimWait>(SimWaitParams {
            node: which.node,
            simulator,
            text: text.clone(),
            gone,
            timeout_ms: Some((timeout_s * 1000.0) as u64),
        })
        .await?;
    let what = if gone { "gone" } else { "on screen" };
    eprintln!("{text:?} is {what} ({})", shot.simulator.name);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_from_the_command_line() {
        let t = |element: &str| Target {
            element: Some(element.into()),
            ..Target::default()
        };
        assert_eq!(t("e12").resolve().unwrap(), Some(UiTarget::by_ref("e12")));
        assert_eq!(
            t("Save").resolve().unwrap(),
            Some(UiTarget::by_text("Save"))
        );
        let at = Target {
            at: Some("120, 300.5".into()),
            ..Target::default()
        };
        let at = at.resolve().unwrap().unwrap();
        assert_eq!((at.x, at.y), (Some(120.0), Some(300.5)));
        assert!(parse_point("120").is_err());
        assert!(parse_point("a,b").is_err());
        assert_eq!(Target::default().resolve().unwrap(), None);
        assert!(Target::default().required().is_err());
    }
}
