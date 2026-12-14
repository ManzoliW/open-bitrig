//! `rigd`: the rig daemon. The same binary runs on the workstation and on a
//! Mac build node (see docs/PRD.md » Architecture).

use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context;
use clap::Parser;
use rig_core::{Config, auth, config};
use rigd::ServerState;
use tokio::net::TcpListener;

mod std_handles;

/// rig daemon: serves clients and drives Mac build nodes.
#[derive(Debug, Parser)]
#[command(name = "rigd", version)]
struct Args {
    /// Config file to use instead of ~/.rig/config.toml.
    #[arg(long, value_name = "PATH")]
    config: Option<PathBuf>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // Before anything is spawned: on Windows, children must not hold rigd's
    // own stdio open after it exits.
    std_handles::keep_out_of_children();
    let args = Args::parse();
    let config = match &args.config {
        Some(path) => Config::load_from(path),
        None => Config::load(),
    }
    .context("loading config")?;
    rig_core::logging::init(&config.log.level);

    let home = config::rig_home()?;
    let tokens = auth::ensure_local_token(&home).context("preparing tokens")?;

    let bind: IpAddr =
        config.daemon.bind.parse().with_context(|| {
            format!("daemon.bind `{}` is not an IP address", config.daemon.bind)
        })?;
    if !bind.is_loopback() {
        tracing::warn!(%bind, "listening beyond this machine without TLS; TLS arrives in M4");
    }
    let listener = TcpListener::bind((bind, config.daemon.port))
        .await
        .with_context(|| format!("cannot listen on {bind}:{}", config.daemon.port))?;

    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        protocol = rig_proto::PROTOCOL_VERSION,
        addr = %listener.local_addr()?,
        "rigd listening"
    );
    if rigd::env::started_from_claude_tool_shell() {
        tracing::warn!(
            "rigd was started from a Claude Code tool shell; agents will not get its \
             session markers or non-interactive defaults (NO_COLOR, GIT_EDITOR, ...). \
             Start rigd from a normal terminal to pass your own settings unchanged"
        );
    }
    let ui_dir = config.daemon.ui_dir.clone().or_else(rigd::ui::default_dir);
    match &ui_dir {
        Some(dir) => tracing::info!(dir = %dir.display(), "serving the web UI"),
        None if rigd::ui::built_in() => tracing::info!("serving the built-in web UI"),
        None => tracing::info!("web UI not built; / shows how to build it"),
    }
    let discovery = if config.node.discovery {
        rigd::discovery::Discovery::start()
    } else {
        rigd::discovery::Discovery::off()
    };
    let state = ServerState::new(tokens, home)
        .context("loading rigd's state")?
        .with_ui_dir(ui_dir)
        .with_loopback_only(bind.is_loopback())
        .with_node_config(config.node.clone())
        .with_discovery(discovery);
    let state = Arc::new(state);
    if let Err(e) = state.start().await {
        tracing::error!("cannot open the node listener: {}", e.message);
    }
    rigd::serve(listener, Arc::clone(&state), shutdown_signal()).await?;
    state.agents().kill_all();
    tracing::info!("rigd stopped");
    Ok(())
}

async fn shutdown_signal() {
    if let Err(e) = tokio::signal::ctrl_c().await {
        tracing::error!("cannot listen for Ctrl-C: {e}");
        std::future::pending::<()>().await;
    }
    tracing::info!("shutting down");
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
