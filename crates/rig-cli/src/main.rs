//! `rig`: command-line client for the local `rigd`.
//!
//! Every action in the desktop app is also available here (PRD FR11).
//! Commands that are not built yet say which milestone implements them.

use std::path::PathBuf;

use anyhow::{Context, bail};
use clap::{Parser, Subcommand};
use rig_core::client::{Client, ClientError, local_url};
use rig_core::{Config, auth, config};
use rig_proto::methods::NodeInfoMethod;

mod agent;

/// Code on any OS, build Apple apps on a paired Mac.
#[derive(Debug, Parser)]
#[command(name = "rig", version, propagate_version = true)]
struct Cli {
    /// Config file to use instead of ~/.rig/config.toml.
    #[arg(long, global = true, value_name = "PATH")]
    config: Option<PathBuf>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Show whether the local rigd is running and which nodes it knows.
    Status,
    /// On a Mac build node: print a one-time pairing code.
    Pair,
    /// Manage Mac build nodes.
    #[command(subcommand)]
    Node(NodeCommand),
    /// Open and inspect projects.
    #[command(subcommand)]
    Project(ProjectCommand),
    /// Build a scheme on a build node.
    Build(BuildArgs),
    /// Build, install and launch the app on a simulator.
    Run(BuildArgs),
    /// Save a PNG screenshot of the running simulator.
    Shot {
        /// Output file.
        #[arg(short, long, default_value = "shot.png")]
        output: PathBuf,
    },
    /// Show build or app logs.
    Logs {
        /// Keep streaming new lines.
        #[arg(short, long)]
        follow: bool,
    },
    /// Run coding agents in their own git worktrees.
    #[command(subcommand)]
    Agent(AgentCommand),
    /// Run the MCP server on stdio, for coding agents.
    Mcp,
}

#[derive(Debug, Subcommand)]
enum NodeCommand {
    /// Pair with a Mac using the code printed by `rig pair`.
    Add {
        /// Host name or IP address of the Mac.
        host: String,
        /// One-time pairing code.
        code: String,
    },
    /// List paired and discovered nodes.
    List,
    /// Forget a paired node.
    Remove {
        /// Node name or host.
        node: String,
    },
}

#[derive(Debug, Subcommand)]
enum ProjectCommand {
    /// Open a project and list its schemes.
    Open {
        /// Folder with an .xcworkspace, .xcodeproj or Package.swift.
        #[arg(default_value = ".")]
        path: PathBuf,
    },
    /// List open projects.
    List,
}

#[derive(Debug, clap::Args)]
struct BuildArgs {
    /// Scheme to build.
    #[arg(short, long)]
    scheme: Option<String>,
    /// Destination, such as a simulator name or UDID.
    #[arg(short, long)]
    destination: Option<String>,
    /// Build configuration.
    #[arg(short = 'c', long, default_value = "Debug")]
    configuration: String,
}

#[derive(Debug, Subcommand)]
enum AgentCommand {
    /// Start an agent in a new git worktree.
    New {
        /// Command to run, such as `claude` or `codex`.
        #[arg(long)]
        cmd: String,
        /// Branch for the worktree: created if missing [default: rig/<cmd>-<id>].
        #[arg(long)]
        branch: Option<String>,
        /// Commit a new branch starts from [default: HEAD].
        #[arg(long)]
        base: Option<String>,
        /// Any folder in the git repository to work on.
        #[arg(long, default_value = ".")]
        repo: PathBuf,
        /// Attach this terminal right away.
        #[arg(short, long)]
        attach: bool,
        /// Arguments for the command, after `--`.
        #[arg(last = true)]
        args: Vec<String>,
    },
    /// List agent sessions.
    List,
    /// Attach this terminal to an agent session.
    Attach {
        /// Session id.
        id: String,
    },
    /// Stop an agent session.
    Stop {
        /// Session id.
        id: String,
    },
}

impl Command {
    /// The build-plan milestone that implements this command.
    fn milestone(&self) -> &'static str {
        match self {
            Command::Status => "M1",
            Command::Agent(_) => "M2",
            Command::Pair | Command::Node(_) => "M4",
            Command::Project(_) | Command::Build(_) => "M5",
            Command::Run(_) | Command::Shot { .. } | Command::Logs { .. } => "M6",
            Command::Mcp => "M7",
        }
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let config = match &cli.config {
        Some(path) => Config::load_from(path),
        None => Config::load(),
    }
    .context("loading config")?;
    rig_core::logging::init(&config.log.level);
    tracing::debug!(?cli.command, "parsed command");

    match cli.command {
        Command::Status => status(&config).await,
        Command::Agent(command) => {
            let client = connect_local(&config).await?;
            let result = match command {
                AgentCommand::New {
                    cmd,
                    branch,
                    base,
                    repo,
                    attach,
                    args,
                } => {
                    let options = agent::NewOptions {
                        cmd,
                        args,
                        repo: &repo,
                        branch,
                        base,
                        attach,
                    };
                    agent::new(&client, options).await
                }
                AgentCommand::List => agent::list(&client).await,
                AgentCommand::Attach { id } => agent::attach(&client, &id).await,
                AgentCommand::Stop { id } => agent::stop(&client, &id).await,
            };
            client.close().await;
            result
        }
        other => bail!(
            "this command is not implemented yet (milestone {})",
            other.milestone()
        ),
    }
}

/// Connects to the local rigd with the local token.
async fn connect_local(config: &Config) -> anyhow::Result<Client> {
    let home = config::rig_home()?;
    let token = auth::read_local_token(&home).with_context(|| {
        format!(
            "no local token in {}; start `rigd` once to create it",
            home.display()
        )
    })?;
    let url = local_url(config.daemon.port);
    match Client::connect(&url, &token).await {
        Ok(client) => Ok(client),
        Err(e) if e.is_connection_refused() => bail!(
            "rigd is not running on port {}; start it with `rigd`",
            config.daemon.port
        ),
        Err(ClientError::Rpc(e)) => bail!("rigd refused the local token: {e}"),
        Err(e) => Err(e.into()),
    }
}

async fn status(config: &Config) -> anyhow::Result<()> {
    let client = connect_local(config).await?;
    let info = client.call::<NodeInfoMethod>(()).await?;
    client.close().await;

    println!("rigd {} is running on {}", info.version, info.name);
    println!("  address   {}", local_url(config.daemon.port));
    println!("  system    {} {}", info.os, info.arch);
    println!("  protocol  {}", info.protocol_version);
    println!("  uptime    {}", format_uptime(info.uptime_ms));
    println!("  nodes     none paired (pairing arrives in M4)");
    Ok(())
}

fn format_uptime(ms: u64) -> String {
    let secs = ms / 1000;
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m {}s", secs / 60, secs % 60),
        _ => format!("{}h {}m", secs / 3600, secs % 3600 / 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn uptime_is_human_readable() {
        assert_eq!(format_uptime(5_400), "5s");
        assert_eq!(format_uptime(125_000), "2m 5s");
        assert_eq!(format_uptime(7_380_000), "2h 3m");
    }

    #[test]
    fn parses_every_fr11_command() {
        for args in [
            &["rig", "status"][..],
            &["rig", "pair"],
            &["rig", "node", "add", "mac.local", "123456"],
            &["rig", "node", "list"],
            &["rig", "node", "remove", "mac"],
            &["rig", "project", "open", "examples/HelloRig"],
            &["rig", "project", "list"],
            &["rig", "build", "--scheme", "HelloRig"],
            &["rig", "run", "-s", "HelloRig", "-d", "iPhone 17"],
            &["rig", "shot", "-o", "out.png"],
            &["rig", "logs", "--follow"],
            &["rig", "agent", "new", "--cmd", "claude"],
            &[
                "rig", "agent", "new", "--cmd", "codex", "-a", "--branch", "x", "--", "--yolo",
            ],
            &["rig", "agent", "list"],
            &["rig", "agent", "attach", "1"],
            &["rig", "agent", "stop", "1"],
            &["rig", "mcp"],
        ] {
            Cli::try_parse_from(args).unwrap_or_else(|e| panic!("{args:?}: {e}"));
        }
    }
}
