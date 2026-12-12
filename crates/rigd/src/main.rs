//! `rigd`: the rig daemon. The same binary runs on the workstation and on a
//! Mac build node (see docs/PRD.md » Architecture).

use std::path::PathBuf;

use anyhow::Context;
use clap::Parser;
use rig_core::Config;

/// rig daemon: serves clients and drives Mac build nodes.
#[derive(Debug, Parser)]
#[command(name = "rigd", version)]
struct Args {
    /// Config file to use instead of ~/.rig/config.toml.
    #[arg(long, value_name = "PATH")]
    config: Option<PathBuf>,
}

fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let config = match &args.config {
        Some(path) => Config::load_from(path),
        None => Config::load(),
    }
    .context("loading config")?;

    rig_core::logging::init(&config.log.level);
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        protocol = rig_proto::PROTOCOL_VERSION,
        bind = %config.daemon.bind,
        port = config.daemon.port,
        "rigd starting"
    );
    tracing::warn!("the WebSocket server arrives in milestone M1; exiting");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_definition_is_valid() {
        Args::command().debug_assert();
    }
}
